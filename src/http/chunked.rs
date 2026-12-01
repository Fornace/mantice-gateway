use super::deadline::ReadDeadline;
use crate::*;
use std::io::{BufRead, BufReader, Cursor};

mod framing;

const MAX_FRAMING_BYTES: usize = 4 * 1024 * 1024;
const MAX_LINE_BYTES: usize = 8192;

struct Input<'a> {
    prefix: Cursor<Vec<u8>>,
    stream: &'a mut TcpStream,
    deadline: ReadDeadline,
}

impl Read for Input<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        self.deadline.remaining()?;
        let buffered = self.prefix.read(bytes)?;
        if buffered > 0 {
            return Ok(buffered);
        }
        self.deadline.read(self.stream, bytes)
    }
}

fn io_error(error: std::io::Error) -> RequestReadError {
    if matches!(
        error.kind(),
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
    ) {
        RequestReadError::Rejected(Box::new(request_timeout_error(
            "request upload timeout: intake deadline exceeded",
        )))
    } else {
        RequestReadError::Malformed(error.to_string())
    }
}

fn malformed(message: &str) -> RequestReadError {
    RequestReadError::Malformed(message.to_string())
}

fn line(reader: &mut impl BufRead, framing_bytes: &mut usize) -> Result<Vec<u8>, RequestReadError> {
    let mut line = Vec::new();
    reader
        .take((MAX_LINE_BYTES + 1) as u64)
        .read_until(b'\n', &mut line)
        .map_err(io_error)?;
    *framing_bytes = framing_bytes.saturating_add(line.len());
    if line.len() > MAX_LINE_BYTES || *framing_bytes > MAX_FRAMING_BYTES {
        return Err(malformed("chunked request framing too large"));
    }
    if !line.ends_with(b"\r\n") {
        return Err(malformed("invalid chunked request line ending"));
    }
    line.truncate(line.len() - 2);
    Ok(line)
}

pub(super) fn read(
    stream: &mut TcpStream,
    prefix: Vec<u8>,
    timeouts: HttpReadTimeouts,
    body_limit: Option<usize>,
) -> Result<Vec<u8>, RequestReadError> {
    let mut reader = BufReader::new(Input {
        prefix: Cursor::new(prefix),
        stream,
        // Chunked senders cannot declare a final size. Bound the entire body
        // stream, including chunk extensions and trailers, not just idle reads.
        deadline: ReadDeadline::new(
            timeouts.body,
            "request upload timeout: intake deadline exceeded",
        ),
    });
    let mut body = Vec::new();
    let mut framing_bytes = 0;
    loop {
        let header = line(&mut reader, &mut framing_bytes)?;
        let length = framing::chunk_length(&header).map_err(malformed)?;
        if length == 0 {
            let trailer_start = framing_bytes;
            loop {
                let trailer = line(&mut reader, &mut framing_bytes)?;
                if framing_bytes - trailer_start > MAX_HEADER_BYTES {
                    return Err(malformed("chunked request trailers too large"));
                }
                if trailer.is_empty() {
                    return Ok(body);
                }
                if !framing::valid_trailer(&trailer) {
                    return Err(malformed("invalid chunked request trailer"));
                }
                // Never merge trailers into auth, routing, framing or any
                // application headers; no supported API consumes trailers.
            }
        }
        if body_limit.is_some_and(|limit| length > limit - body.len()) {
            return Err(super::body_too_large());
        }
        let mut remaining = length;
        while remaining > 0 {
            let available = reader.fill_buf().map_err(io_error)?;
            if available.is_empty() {
                return Err(malformed("short chunked request body"));
            }
            let count = remaining.min(available.len());
            let reserve = if let Some(limit) = body_limit {
                let needed = body.len() + count;
                if needed > body.capacity() {
                    let capacity = body.capacity().saturating_mul(2).clamp(needed, limit);
                    body.try_reserve_exact(capacity - body.len())
                } else {
                    Ok(())
                }
            } else {
                body.try_reserve(count)
            };
            reserve.map_err(|_| {
                RequestReadError::Rejected(Box::new(HttpResponse::error(
                    503,
                    "request buffer unavailable",
                )))
            })?;
            body.extend_from_slice(&available[..count]);
            reader.consume(count);
            remaining -= count;
        }
        let mut delimiter = [0; 2];
        reader.read_exact(&mut delimiter).map_err(io_error)?;
        if delimiter != *b"\r\n" {
            return Err(malformed("invalid chunked request data ending"));
        }
        framing_bytes = framing_bytes.saturating_add(2);
    }
}
