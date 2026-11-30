use crate::*;

pub(crate) const SYSTEMD_LISTEN_FDS_START: c_int = 3;
pub(crate) fn inherited_listeners() -> Result<Option<Vec<TcpListener>>, String> {
    #[cfg(unix)]
    {
        let Ok(listen_pid) = env::var("LISTEN_PID") else {
            return Ok(None);
        };
        let Ok(listen_fds) = env::var("LISTEN_FDS") else {
            return Ok(None);
        };
        let listen_pid = listen_pid
            .parse::<u32>()
            .map_err(|_| "invalid LISTEN_PID".to_string())?;
        let listen_fds = listen_fds
            .parse::<c_int>()
            .map_err(|_| "invalid LISTEN_FDS".to_string())?;
        if listen_pid != process::id() || listen_fds <= 0 {
            return Ok(None);
        }
        if listen_fds > 2 {
            return Err(format!(
                "expected at most 2 inherited listeners, got {listen_fds}"
            ));
        }
        let listeners = (0..listen_fds)
            .map(|index| unsafe { TcpListener::from_raw_fd(SYSTEMD_LISTEN_FDS_START + index) })
            .collect();
        return Ok(Some(listeners));
    }
    #[allow(unreachable_code)]
    Ok(None)
}

pub(crate) fn accept_available(
    listener: &TcpListener,
    pool: &ThreadPool,
    batch_limit: usize,
) -> Result<bool, String> {
    let mut accepted = false;
    for _ in 0..batch_limit {
        match listener.accept() {
            Ok((stream, _)) => {
                accepted = true;
                pool.execute(stream);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Ok(accepted),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(format!("accept error: {error}")),
        }
    }
    Ok(accepted)
}

pub(crate) fn reject_available(
    listener: &TcpListener,
    batch_limit: usize,
    rejection: ConnectionRejection,
) -> Result<bool, String> {
    let mut accepted = false;
    for _ in 0..batch_limit {
        match listener.accept() {
            Ok((stream, _)) => {
                accepted = true;
                reject_connection(stream, rejection);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Ok(accepted),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(format!("accept error while draining: {error}")),
        }
    }
    Ok(accepted)
}
