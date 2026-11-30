//! Absolute intake budgets: receiving another byte never restarts the clock.
use crate::*;

#[derive(Clone, Copy)]
pub struct HttpReadTimeouts {
    pub(super) header: Duration,
    pub(super) body: Duration,
}

impl Default for HttpReadTimeouts {
    fn default() -> Self {
        Self {
            header: Duration::from_secs(15),
            body: Duration::from_secs(120),
        }
    }
}

impl HttpReadTimeouts {
    pub(crate) fn from_env() -> Self {
        Self {
            header: Duration::from_millis(
                env_u64("REQUEST_HEADER_TIMEOUT_MS", 15_000).clamp(100, 120_000),
            ),
            body: Duration::from_millis(
                env_u64("REQUEST_BODY_TIMEOUT_MS", 120_000).clamp(1_000, 1_800_000),
            ),
        }
    }

    pub(crate) fn control() -> Self {
        Self {
            header: Duration::from_secs(2),
            body: Duration::from_secs(2),
        }
    }
}

pub(super) struct ReadDeadline {
    end: Instant,
    message: &'static str,
}

impl ReadDeadline {
    pub(super) fn new(budget: Duration, message: &'static str) -> Self {
        Self {
            end: Instant::now() + budget,
            message,
        }
    }

    pub(super) fn remaining(&self) -> std::io::Result<Duration> {
        let remaining = self.end.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                self.message,
            ))
        } else {
            Ok(remaining)
        }
    }

    pub(super) fn read(&self, stream: &mut TcpStream, bytes: &mut [u8]) -> std::io::Result<usize> {
        loop {
            // Allow uploads to survive network stalls within the absolute intake budget.
            stream.set_read_timeout(Some(self.remaining()?.min(Duration::from_secs(120))))?;
            match stream.read(bytes) {
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                result => {
                    self.remaining()?;
                    return result;
                }
            }
        }
    }

    pub(super) fn error(&self, error: std::io::Error) -> RequestReadError {
        if matches!(
            error.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
        ) {
            RequestReadError::Rejected(Box::new(request_timeout_error(self.message)))
        } else {
            RequestReadError::Malformed(error.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_read_survives_a_stall_longer_than_thirty_seconds() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let sender = thread::spawn(move || {
            let mut client = TcpStream::connect(address).unwrap();
            thread::sleep(Duration::from_secs(31));
            client.write_all(b"x").unwrap();
        });
        let (mut stream, _) = listener.accept().unwrap();
        let deadline = ReadDeadline::new(Duration::from_secs(40), "upload timeout");
        let mut byte = [0];
        assert_eq!(deadline.read(&mut stream, &mut byte).unwrap(), 1);
        assert_eq!(byte, *b"x");
        sender.join().unwrap();
    }
}
