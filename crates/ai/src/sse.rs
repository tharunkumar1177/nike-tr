//! Splits a server-sent events body into its `data:` payloads as the bytes arrive.

/// Collects body bytes and yields each complete `data:` line. Bytes are kept until their
/// line ends, so a character split across network chunks is never cut.
#[derive(Debug, Default)]
pub struct EventStream {
    pending: Vec<u8>,
}

impl EventStream {
    /// Adds `bytes` and returns the payloads of the `data:` lines they complete.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        self.pending.extend_from_slice(bytes);
        let mut payloads = Vec::new();
        while let Some(end) = self.pending.iter().position(|&byte| byte == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=end).collect();
            payloads.extend(payload(&line));
        }
        payloads
    }

    /// The payload of a last line the body did not end with a line break.
    pub fn finish(&mut self) -> Option<String> {
        let line = std::mem::take(&mut self.pending);
        payload(&line)
    }
}

/// The payload of one line when it is a `data:` field. Comments, other fields, and the
/// blank lines between events carry nothing.
fn payload(line: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(line);
    let text = text.trim_end_matches(['\r', '\n']);
    let data = text.strip_prefix("data:")?;
    Some(data.strip_prefix(' ').unwrap_or(data).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payloads_split_across_chunks_are_joined() {
        let mut stream = EventStream::default();
        assert!(stream.push(b"data: {\"a\"").is_empty());
        let payloads = stream.push(b":1}\r\n\r\ndata: [DONE]\n");
        assert_eq!(payloads, ["{\"a\":1}", "[DONE]"]);
        assert_eq!(stream.finish(), None);
    }

    #[test]
    fn comments_and_other_fields_are_skipped() {
        let mut stream = EventStream::default();
        let body = b": keep-alive\nevent: message\nid: 7\ndata:x\n\ndata: y";
        assert_eq!(stream.push(body), ["x"]);
        assert_eq!(stream.finish().as_deref(), Some("y"));
    }

    #[test]
    fn a_character_split_between_chunks_survives() {
        let mut stream = EventStream::default();
        let text = "data: Ω\n".as_bytes();
        assert!(stream.push(&text[..7]).is_empty());
        assert_eq!(stream.push(&text[7..]), ["Ω"]);
    }
}
