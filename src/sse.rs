//! Shared SSE framing: preserve UTF-8 bytes and normalize wire newlines.
pub fn data_value(line: &str) -> Option<&str> {
    line.strip_prefix("data:")
        .or_else(|| (line == "data").then_some(""))
        .map(|value| value.strip_prefix(' ').unwrap_or(value))
}

pub fn payload(block: &str) -> Option<String> {
    let values: Vec<_> = block.lines().filter_map(data_value).collect();
    (!values.is_empty()).then(|| values.join("\n"))
}

pub(crate) const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const FRAME_TOO_LARGE: &str = "upstream SSE frame exceeds the byte limit";

#[derive(Default)]
pub struct Frames {
    pending: Vec<u8>,
    after_cr: bool,
    first: bool,
    exceeded: bool,
}

impl Frames {
    pub fn new() -> Self {
        Self {
            first: true,
            ..Self::default()
        }
    }

    pub fn push(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut frames = Vec::new();
        if self.exceeded {
            return frames;
        }
        for &byte in bytes {
            let skip_lf = self.after_cr && byte == b'\n';
            self.after_cr = byte == b'\r';
            if skip_lf {
                continue;
            }
            if self.pending.len() >= MAX_FRAME_BYTES {
                self.pending.clear();
                self.exceeded = true;
                break;
            }
            self.pending.push(if self.after_cr { b'\n' } else { byte });
            if self.pending.ends_with(b"\n\n") {
                let mut frame = std::mem::take(&mut self.pending);
                frame.truncate(frame.len() - 2);
                if self.first && frame.starts_with(b"\xef\xbb\xbf") {
                    frame.drain(..3);
                }
                self.first = false;
                frames.push(frame);
            }
        }
        frames
    }

    pub fn exceeded(&self) -> bool {
        self.exceeded
    }

    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    pub fn has_pending(&self) -> bool {
        self.pending.iter().any(|byte| !byte.is_ascii_whitespace())
    }

    pub fn discard_pending(&mut self) {
        self.pending.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_fields_follow_literal_sse_rules() {
        assert_eq!(payload(": data: ignored\nevent: delta"), None);
        assert_eq!(payload("data"), Some(String::new()));
        assert_eq!(
            payload("data: one\ndata\ndata:  two"),
            Some("one\n\n two".into())
        );
        assert_eq!(payload("Data: wrong case"), None);
    }

    #[test]
    fn bytewise_bom_unicode_and_crlf_are_preserved() {
        let mut frames = Frames::new();
        let mut output = Vec::new();
        for byte in "\u{feff}data: 🦀\r\n\r\ndata: next\r\r".bytes() {
            output.extend(frames.push(&[byte]));
        }
        assert_eq!(
            output,
            vec!["data: 🦀".as_bytes().to_vec(), b"data: next".to_vec()]
        );
    }

    #[test]
    fn caps_pending_bytes_but_not_the_sum_of_complete_events() {
        let mut frames = Frames::new();
        let body = vec![b'x'; MAX_FRAME_BYTES - 2];
        for _ in 0..3 {
            assert!(frames.push(&body).is_empty());
            assert_eq!(frames.push(b"\n\n")[0], body);
        }
        assert!(!frames.exceeded());
        frames.push(&vec![b'x'; MAX_FRAME_BYTES]);
        assert_eq!(frames.pending_len(), MAX_FRAME_BYTES);
        assert!(frames.push(b"x\n\ndata: [DONE]\n\n").is_empty());
        assert!(frames.exceeded());
        assert_eq!(frames.pending_len(), 0);
    }

    #[test]
    fn partial_event_is_not_dispatched() {
        let mut frames = Frames::new();
        assert!(frames.push(b"data: partial\n").is_empty());
        frames.discard_pending();
        assert!(frames.push(b"\n").is_empty());
    }
}
