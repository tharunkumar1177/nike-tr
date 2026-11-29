//! Circuit generation end to end: a real HTTP server on the loopback interface plays the
//! model, and every reply is compiled, checked against the electrical rules, and simulated
//! with real ngspice. CI downloads the pinned ngspice library and sets `TRON_NGSPICE`.

mod common;

use std::convert::Infallible;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

use common::{DIVIDER, blank_project, library, ngspice, uuids};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use tron_ai::{Client, Endpoint, GenerateError, Generated, Generator, Phase, Request, Simulator};

/// What a generation returns with the test library.
type Outcome = Result<Generated, GenerateError<Infallible>>;

/// A reply that names a part type the language doesn't have.
const UNREADABLE: &str = "Here is the circuit:\n```tron\npart R1 Q 1k\n```";

/// A circuit whose inverter input is on a net nothing drives.
const UNDRIVEN: &str = "\
```tron
part V1 V dc 5
part R1 R 10k
part U1 74xGxx:74LVC1G04
net VIN V1.1 R1.1
net GND V1.2 R1.2 U1.3
net A U1.2
net +5V U1.5
analysis op
assert V(VIN) ~ 5 tol 0.01
```";

/// A sine into a divider, measured over two periods.
const SINE: &str = "\
part V1 V sin 0 1 1k
part R1 R 1k
part R2 R 1k
net IN V1.1 R1.1
net OUT R1.2 R2.1
net GND V1.2 R2.2
analysis tran 10u 2m
assert max V(OUT) ~ 0.5 tol 0.02
assert pp V(OUT) ~ 1 tol 0.04
assert rms I(V1) ~ 0.3536m tol 0.02m
assert V(OUT) at 0.25m ~ 0.5 tol 0.02
";

/// A chat completion whose message is `text`.
fn completion(text: &str) -> String {
    let message = json!({ "role": "assistant", "content": text });
    let choice = json!({ "index": 0, "message": message, "finish_reason": "stop" });
    json!({ "object": "chat.completion", "choices": [choice] }).to_string()
}

/// A server that answers one connection per reply, in order, and keeps each request body.
struct Server {
    base: String,
    bodies: Arc<Mutex<Vec<Value>>>,
}

impl Server {
    /// The request bodies received so far.
    fn bodies(&self) -> Vec<Value> {
        self.bodies.lock().unwrap().clone()
    }

    /// A keyless client for this server.
    fn client(&self) -> Client {
        let endpoint = Endpoint::parse(&self.base).unwrap();
        Client::new(endpoint, None, "Tron-test").unwrap()
    }
}

/// Starts a server whose replies are completions of `texts`.
fn serve(texts: &[&str]) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&bodies);
    let replies: Vec<String> = texts.iter().map(|text| completion(text)).collect();
    thread::spawn(move || {
        for reply in replies {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            seen.lock().unwrap().push(read_body(&stream));
            respond(stream, &reply);
        }
    });
    Server { base, bodies }
}

/// Reads a request and returns its JSON body.
fn read_body(stream: &TcpStream) -> Value {
    let mut reader = BufReader::new(stream);
    let mut length = 0;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    serde_json::from_slice(&body).unwrap()
}

/// Sends `body` as a whole JSON reply.
fn respond(mut stream: TcpStream, body: &str) {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
    let _ = stream.flush();
}

/// Runs `future` to completion on a fresh runtime.
fn run<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

/// Generates from `server` with up to `attempts` attempts on a blank design, and returns
/// the result with every step reported as `(attempt, phase)`.
fn generate(server: &Server, attempts: u32) -> (Outcome, Vec<(u32, Phase)>) {
    let client = server.client();
    let base = blank_project();
    let mut parts = library();
    let simulator = Simulator {
        ngspice: ngspice(),
        code_models: None,
    };
    let mut generator = Generator {
        client: &client,
        base: &base,
        library: &mut parts,
        simulator: &simulator,
    };
    let request = Request {
        model: "small",
        prompt: "A 5 V to 2.5 V divider.",
        design: "Project: generated",
        max_attempts: attempts,
    };
    let mut steps = Vec::new();
    let cancel = CancellationToken::new();
    let mut fresh = uuids();
    let progress = |step: tron_ai::Progress<'_>| steps.push((step.attempt, step.phase));
    let result = run(generator.generate(&request, &mut fresh, &cancel, progress));
    (result, steps)
}

/// The chat messages of a request body as `(role, content)`.
fn messages(body: &Value) -> Vec<(String, String)> {
    let list = body["messages"].as_array().unwrap();
    let pair = |message: &Value| {
        let role = message["role"].as_str().unwrap().to_owned();
        let content = message["content"].as_str().unwrap().to_owned();
        (role, content)
    };
    list.iter().map(pair).collect()
}

#[test]
fn failed_attempts_go_back_to_the_model_until_a_circuit_passes() {
    let divider = format!("```tron\n{DIVIDER}```");
    let server = serve(&[UNREADABLE, UNDRIVEN, &divider]);
    let (result, steps) = generate(&server, 3);
    let generated = match result {
        Ok(generated) => generated,
        Err(error) => panic!("{error:?}"),
    };

    let phases: Vec<Phase> = generated
        .attempts
        .iter()
        .map(|attempt| attempt.phase)
        .collect();
    let expected = [Phase::Compiling, Phase::CheckingErc, Phase::Passed];
    assert_eq!(phases, expected);
    let unreadable = &generated.attempts[0].log;
    assert!(unreadable.contains("line 1, column 9"), "{unreadable}");
    let undriven = &generated.attempts[1].log;
    assert!(undriven.contains("Input pin not driven"), "{undriven}");

    assert_eq!(generated.results.len(), 1);
    let result = &generated.results[0];
    assert!(result.passed);
    assert_eq!(result.unit, "V");
    assert!((result.measured - 2.5).abs() < 1e-6, "{}", result.measured);
    assert_eq!(generated.circuit.symbols.len(), 5);
    let preview = generated.preview.schematic().symbols();
    assert_eq!(preview.len(), 5);

    let first = steps.first().copied();
    assert_eq!(first, Some((1, Phase::Requesting)));
    assert_eq!(steps.last().copied(), Some((3, Phase::Passed)));
    assert!(steps.contains(&(2, Phase::Failed)));
    assert!(steps.contains(&(3, Phase::Simulating)));

    let bodies = server.bodies();
    assert_eq!(bodies.len(), 3);
    let last = messages(&bodies[2]);
    let roles: Vec<&str> = last.iter().map(|(role, _)| role.as_str()).collect();
    let expected = ["system", "user", "assistant", "user", "assistant", "user"];
    assert_eq!(roles, expected);
    assert!(last[1].1.contains("A 5 V to 2.5 V divider."));
    assert!(last[1].1.ends_with("Project: generated"));
    assert_eq!(last[2].1, UNREADABLE);
    assert!(last[3].1.contains("line 1, column 9"), "{}", last[3].1);
    assert!(last[5].1.contains("Input pin not driven"), "{}", last[5].1);
}

#[test]
fn a_generation_stops_when_its_attempts_run_out() {
    let wrong = DIVIDER.replace("~ 2.5", "~ 3");
    let server = serve(&[&wrong, &wrong, &wrong]);
    let (result, steps) = generate(&server, 2);
    let Err(GenerateError::Exhausted(attempts)) = result else {
        panic!("expected the attempts to run out");
    };
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[1].number, 2);
    assert_eq!(attempts[1].phase, Phase::Simulating);
    let log = &attempts[1].log;
    let failure = "FAIL V(OUT) ~ 3 tol 0.05 (measured 2.5 V)";
    assert!(log.contains(failure), "{log}");
    assert_eq!(server.bodies().len(), 2);
    assert_eq!(steps.last().copied(), Some((2, Phase::Failed)));
}

#[test]
fn transient_assertions_measure_the_whole_waveform() {
    let server = serve(&[SINE]);
    let (result, _) = generate(&server, 1);
    let generated = match result {
        Ok(generated) => generated,
        Err(error) => panic!("{error:?}"),
    };
    let units: Vec<&str> = generated.results.iter().map(|found| found.unit).collect();
    assert_eq!(units, ["V", "V", "A", "V"]);
    let failed: Vec<&str> = generated
        .results
        .iter()
        .filter(|result| !result.passed)
        .map(|result| result.text.as_str())
        .collect();
    assert!(failed.is_empty(), "{failed:?}");
    let rms = generated.results[2].measured;
    assert!((rms - 0.3536e-3).abs() < 0.02e-3, "{rms}");
}
