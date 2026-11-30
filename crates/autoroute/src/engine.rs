//! Running freerouting's command-line build on an exported design.
//!
//! The router runs headless in a working folder Tron owns: it reads `board.dsn`, writes
//! `board.ses` and a result manifest, and keeps its settings and data there rather than
//! in the user's profile. Its log lines are passed on as they come, for progress. The run
//! stops when the caller cancels it, and is killed if it outlives its timeout by more
//! than a grace period, since the router stops itself at the timeout and only saves.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::num::NonZeroUsize;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use tron_core::{DesignRules, Nm};

use crate::dsn::{CLEARANCE_MARGIN, um};
use crate::ses::{self, MAX_SESSION_BYTES, SessionFile};

/// The router passes a run may take.
pub const MAX_PASSES: RangeInclusive<u32> = 1..=1000;
/// The worker threads a run may use.
pub const MAX_THREADS: RangeInclusive<u32> = 1..=256;
/// The minutes a run may take before the router stops and saves what it has.
pub const TIMEOUT_MINUTES: RangeInclusive<u32> = 1..=120;
/// How long past its timeout a run may take to save before it is killed.
const GRACE: Duration = Duration::from_secs(120);
/// How often the run checks for cancellation and exit.
const POLL: Duration = Duration::from_millis(100);
/// How long output that was still in flight when the router exited is waited for.
const DRAIN: Duration = Duration::from_secs(2);
/// The log lines kept to explain a failure.
const LOG_LINES: usize = 200;
/// The longest log line passed on, in bytes; longer ones are split.
const MAX_LINE_BYTES: u64 = 4096;

const IO_FAILED: &str = "The autorouter's working files couldn't be used";
const SPAWN_FAILED: &str = "The autorouter couldn't be started";

/// How a run is bounded. Not saved with the project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub max_passes: u32,
    pub max_threads: u32,
    pub timeout_minutes: u32,
}

impl Default for Settings {
    /// 100 passes on all but one of the machine's cores, for at most 10 minutes.
    fn default() -> Settings {
        let cores = thread::available_parallelism().map_or(2, NonZeroUsize::get);
        let threads = u32::try_from(cores - 1).unwrap_or(u32::MAX);
        Settings {
            max_passes: 100,
            max_threads: threads.clamp(*MAX_THREADS.start(), *MAX_THREADS.end()),
            timeout_minutes: 10,
        }
    }
}

impl Settings {
    /// Fails with a message for the user when a setting is out of its range.
    pub fn check(&self) -> Result<(), String> {
        let check = |value: u32, range: &RangeInclusive<u32>, what: &str| {
            if range.contains(&value) {
                Ok(())
            } else {
                let (low, high) = (range.start(), range.end());
                Err(format!("{what} must be between {low} and {high}."))
            }
        };
        check(self.max_passes, &MAX_PASSES, "Passes")?;
        check(self.max_threads, &MAX_THREADS, "Threads")?;
        check(
            self.timeout_minutes,
            &TIMEOUT_MINUTES,
            "The time limit in minutes",
        )
    }
}

/// What a run is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Writing the design for the router.
    Exporting,
    /// Routing the connections.
    Routing,
    /// Shortening the routes and removing vias.
    Optimizing,
    /// Writing the routes.
    Saving,
    /// Reading the routes into the board.
    Importing,
}

/// Lowercased log text that starts each phase, in the wordings freerouting has used.
const PHASE_MARKERS: [(&str, Phase); 6] = [
    ("auto-routing stage started", Phase::Routing),
    ("starting auto-routing", Phase::Routing),
    ("starting autorouting", Phase::Routing),
    ("optimization stage started", Phase::Optimizing),
    ("starting route optimization", Phase::Optimizing),
    ("saving output file", Phase::Saving),
];

/// The phase a router log line starts, if it starts one.
pub fn phase_of(line: &str) -> Option<Phase> {
    let line = line.to_ascii_lowercase();
    PHASE_MARKERS
        .iter()
        .find(|(marker, _)| line.contains(marker))
        .map(|&(_, phase)| phase)
}

/// A finished run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// The routes the router returned.
    pub session: SessionFile,
    /// Whether the router stopped at the time limit with routing still to do.
    pub timed_out: bool,
}

/// Why a run returned no routes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    /// A setting is out of range.
    Settings(String),
    /// The working folder couldn't be written or read.
    Io(String),
    /// The router couldn't be started.
    Spawn(String),
    /// The caller cancelled the run.
    Cancelled,
    /// The router stopped without usable routes. `log` is the end of its output.
    Failed { message: String, log: String },
}

impl fmt::Display for EngineError {
    /// The reason, for the user.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EngineError::Settings(message) => f.write_str(message),
            EngineError::Io(message) => write!(f, "{IO_FAILED}: {message}"),
            EngineError::Spawn(message) => write!(f, "{SPAWN_FAILED}: {message}"),
            EngineError::Cancelled => f.write_str("Autorouting was cancelled."),
            EngineError::Failed { message, .. } => f.write_str(message),
        }
    }
}

impl std::error::Error for EngineError {}

/// The files of a run in its working folder.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Files {
    dsn: PathBuf,
    ses: PathBuf,
    result: PathBuf,
    data: PathBuf,
}

impl Files {
    /// The files of a run in `dir`.
    fn in_dir(dir: &Path) -> Files {
        Files {
            dsn: dir.join("board.dsn"),
            ses: dir.join("board.ses"),
            result: dir.join("result.json"),
            data: dir.join("data"),
        }
    }
}

/// `HH:MM:SS` for `minutes`.
fn timeout_text(minutes: u32) -> String {
    format!("{:02}:{:02}:00", minutes / 60, minutes % 60)
}

/// `--name=path`, keeping a path that isn't Unicode intact.
fn path_flag(name: &str, path: &Path) -> OsString {
    let mut flag = OsString::from(format!("--{name}="));
    flag.push(path);
    flag
}

/// The router's command line: headless, without analytics or a log file, bounded by
/// `settings`, and routing with `rules` plus [`CLEARANCE_MARGIN`] from the edge.
fn arguments(files: &Files, settings: &Settings, rules: &DesignRules) -> Vec<OsString> {
    let edge = um((rules.edge_clearance + CLEARANCE_MARGIN).0);
    let neck = um(rules.min_track_width.min(rules.track_width).max(Nm(1)).0);
    let (passes, threads) = (settings.max_passes, settings.max_threads);
    let timeout = timeout_text(settings.timeout_minutes);
    let flags = [
        "--gui.enabled=false".to_owned(),
        format!("--router.autorouter.max_passes={passes}"),
        format!("--router.max_threads={threads}"),
        format!("--router.job_timeout={timeout}"),
        format!("--router.neck_width_um={neck}"),
        format!("--router.copper_to_edge_clearance_um={edge}"),
        "--usage_and_diagnostic_data.disable_analytics=true".to_owned(),
        "--logging.file.enabled=false".to_owned(),
        "--logging.console.level=INFO".to_owned(),
    ];
    let mut arguments: Vec<OsString> = vec![
        "-de".into(),
        files.dsn.clone().into(),
        "-do".into(),
        files.ses.clone().into(),
    ];
    arguments.extend(flags.into_iter().map(OsString::from));
    arguments.push(path_flag("user_data_path", &files.data));
    arguments.push(path_flag("router.result_json", &files.result));
    arguments
}

/// Keeps the router from opening a console window.
#[cfg(windows)]
fn hide_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

/// Keeps the router from opening a console window: nothing to do off Windows.
#[cfg(not(windows))]
fn hide_window(_command: &mut Command) {}

/// Sends each line of `stream` to `lines` until it ends.
fn forward(stream: impl Read + Send + 'static, lines: Sender<String>) {
    thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut buffer = Vec::new();
        loop {
            buffer.clear();
            let mut limited = reader.by_ref().take(MAX_LINE_BYTES);
            match limited.read_until(b'\n', &mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let line = String::from_utf8_lossy(&buffer).trim_end().to_owned();
                    if lines.send(line).is_err() {
                        break;
                    }
                }
            }
        }
    });
}

/// The log of a run: its last [`LOG_LINES`] lines.
struct Log(VecDeque<String>);

impl Log {
    /// Keeps `line`, dropping the oldest once full.
    fn push(&mut self, line: &str) {
        if self.0.len() == LOG_LINES {
            self.0.pop_front();
        }
        self.0.push_back(line.to_owned());
    }

    /// The kept lines, one per line.
    fn text(&self) -> String {
        let lines: Vec<&str> = self.0.iter().map(String::as_str).collect();
        lines.join("\n")
    }
}

/// Kills `child` and waits for it to exit.
fn stop(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Routes `dsn` with the router at `exe` in the working folder `dir`, bounded by
/// `settings` and keeping `rules`' edge clearance. Each log line goes to `on_line`; the
/// run stops as soon as `cancelled` returns true.
pub fn run(
    exe: &Path,
    dir: &Path,
    dsn: &str,
    settings: &Settings,
    rules: &DesignRules,
    cancelled: &dyn Fn() -> bool,
    on_line: &mut dyn FnMut(&str),
) -> Result<Outcome, EngineError> {
    settings.check().map_err(EngineError::Settings)?;
    let io = |error: std::io::Error| EngineError::Io(error.to_string());
    let files = Files::in_dir(dir);
    fs::create_dir_all(&files.data).map_err(io)?;
    for stale in [&files.ses, &files.result] {
        match fs::remove_file(stale) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(io(error)),
            _ => {}
        }
    }
    fs::write(&files.dsn, dsn).map_err(io)?;

    let mut command = Command::new(exe);
    command
        .args(arguments(&files, settings, rules))
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_window(&mut command);
    let mut child = command
        .spawn()
        .map_err(|error| EngineError::Spawn(error.to_string()))?;
    let (sender, receiver) = mpsc::channel();
    if let Some(stdout) = child.stdout.take() {
        forward(stdout, sender.clone());
    }
    if let Some(stderr) = child.stderr.take() {
        forward(stderr, sender);
    }

    let mut log = Log(VecDeque::new());
    let mut record = |line: &str| {
        log.push(line);
        on_line(line);
    };
    let limit = Duration::from_secs(u64::from(settings.timeout_minutes) * 60) + GRACE;
    let deadline = Instant::now() + limit;
    let status = watch(&mut child, &receiver, deadline, cancelled, &mut record);
    let drained = Instant::now() + DRAIN;
    while let Ok(line) = receiver.recv_timeout(drained.saturating_duration_since(Instant::now())) {
        record(&line);
    }
    let status = match status {
        Ok(status) => status,
        Err(Watch::Cancelled) => return Err(EngineError::Cancelled),
        Err(Watch::Overdue) => {
            return Err(EngineError::Failed {
                message: "The autorouter didn't finish in time and was stopped.".to_owned(),
                log: log.text(),
            });
        }
        Err(Watch::Io(error)) => return Err(io(error)),
    };

    let failed = |message: &str| EngineError::Failed {
        message: message.to_owned(),
        log: log.text(),
    };
    if !status.success() {
        return Err(failed("The autorouter stopped with an error."));
    }
    let size = fs::metadata(&files.ses).map(|metadata| metadata.len());
    match size {
        Ok(size) if size <= MAX_SESSION_BYTES as u64 => {}
        Ok(_) => return Err(failed("The autorouter's result is too large to read.")),
        Err(_) => return Err(failed("The autorouter finished without writing a result.")),
    }
    let text = fs::read_to_string(&files.ses).map_err(io)?;
    let session = ses::parse(&text);
    let session = session.map_err(|error| failed(&error.to_string()))?;
    let timed_out = fs::read_to_string(&files.result).is_ok_and(|text| text.contains("TIMED_OUT"));
    Ok(Outcome { session, timed_out })
}

/// Why watching a run ended before the router exited.
enum Watch {
    Cancelled,
    Overdue,
    Io(std::io::Error),
}

/// Passes `child`'s lines from `lines` to `on_line` until it exits, killing it when
/// `cancelled` returns true or `deadline` passes.
fn watch(
    child: &mut Child,
    lines: &Receiver<String>,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
    on_line: &mut dyn FnMut(&str),
) -> Result<ExitStatus, Watch> {
    loop {
        match lines.recv_timeout(POLL) {
            Ok(line) => on_line(&line),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => thread::sleep(POLL),
        }
        if cancelled() {
            stop(child);
            return Err(Watch::Cancelled);
        }
        if Instant::now() >= deadline {
            stop(child);
            return Err(Watch::Overdue);
        }
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {}
            Err(error) => {
                stop(child);
                return Err(Watch::Io(error));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_stay_in_range() {
        assert_eq!(Settings::default().check(), Ok(()));
        let settings = |max_passes, max_threads, timeout_minutes| Settings {
            max_passes,
            max_threads,
            timeout_minutes,
        };
        assert_eq!(settings(1, 1, 1).check(), Ok(()));
        assert_eq!(settings(1000, 256, 120).check(), Ok(()));
        assert!(settings(0, 1, 1).check().is_err());
        assert!(settings(1001, 1, 1).check().is_err());
        assert!(settings(1, 0, 1).check().is_err());
        assert!(settings(1, 257, 1).check().is_err());
        assert!(settings(1, 1, 0).check().is_err());
        assert_eq!(
            settings(1, 1, 121).check(),
            Err("The time limit in minutes must be between 1 and 120.".to_owned())
        );
    }

    #[test]
    fn log_lines_start_phases() {
        let line = "2026-11-30 12:00:00.000 INFO  Starting auto-routing...";
        assert_eq!(phase_of(line), Some(Phase::Routing));
        let line = "INFO Starting route optimization (2 threads)";
        assert_eq!(phase_of(line), Some(Phase::Optimizing));
        let line = "INFO Saving output file 'C:\\work\\board.ses'";
        assert_eq!(phase_of(line), Some(Phase::Saving));
        assert_eq!(phase_of("INFO Auto-routing pass #3 completed"), None);
        let line = "INFO [6D7BC2] Auto-routing stage started on board 'b' with baseline";
        assert_eq!(phase_of(line), Some(Phase::Routing));
        let line = "INFO [6D7BC2] Optimization stage started on board 'b'.";
        assert_eq!(phase_of(line), Some(Phase::Optimizing));
        let line = "INFO [6D7BC2] Auto-routing stage completed: 0 unrouted";
        assert_eq!(phase_of(line), None);
    }

    #[test]
    fn timeouts_are_hours_and_minutes() {
        assert_eq!(timeout_text(1), "00:01:00");
        assert_eq!(timeout_text(90), "01:30:00");
        assert_eq!(timeout_text(120), "02:00:00");
    }

    #[test]
    fn the_command_line_bounds_the_run_and_keeps_data_local() {
        let files = Files::in_dir(Path::new("work"));
        let settings = Settings {
            max_passes: 25,
            max_threads: 3,
            timeout_minutes: 5,
        };
        let arguments = arguments(&files, &settings, &DesignRules::default());
        let arguments: Vec<String> = arguments
            .iter()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect();
        let data = format!("--user_data_path={}", files.data.display());
        let result = format!("--router.result_json={}", files.result.display());
        for expected in [
            "-de",
            "-do",
            "--gui.enabled=false",
            "--router.autorouter.max_passes=25",
            "--router.max_threads=3",
            "--router.job_timeout=00:05:00",
            "--router.neck_width_um=200",
            "--router.copper_to_edge_clearance_um=501",
            "--usage_and_diagnostic_data.disable_analytics=true",
            "--logging.file.enabled=false",
            data.as_str(),
            result.as_str(),
        ] {
            assert!(arguments.contains(&expected.to_owned()), "{expected}");
        }
        assert_eq!(arguments[1], files.dsn.display().to_string());
        assert_eq!(arguments[3], files.ses.display().to_string());
    }

    #[test]
    fn a_missing_router_fails_to_start() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("missing-router.exe");
        let outcome = run(
            &exe,
            dir.path(),
            "(pcb)",
            &Settings::default(),
            &DesignRules::default(),
            &|| false,
            &mut |_| {},
        );
        assert!(matches!(outcome, Err(EngineError::Spawn(_))));
        assert!(dir.path().join("board.dsn").is_file());
    }

    #[test]
    fn bad_settings_fail_before_anything_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings {
            timeout_minutes: 0,
            ..Settings::default()
        };
        let outcome = run(
            Path::new("router"),
            dir.path(),
            "(pcb)",
            &settings,
            &DesignRules::default(),
            &|| false,
            &mut |_| {},
        );
        assert!(matches!(outcome, Err(EngineError::Settings(_))));
        assert!(!dir.path().join("board.dsn").exists());
    }
}
