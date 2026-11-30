use crate::*;

pub(crate) fn reject_connection(mut stream: TcpStream, rejection: ConnectionRejection) {
    let _ = early_response(&mut stream, rejection.response());
}

/// RFC9112 section9.6: finish the error before closing unread client input.
/// Bounded by time and fixed buffer space; never execute a rejected request.
fn early_response(stream: &mut TcpStream, response: HttpResponse) -> Result<(), String> {
    let started = Instant::now();
    let budget = Duration::from_millis(25);
    stream.set_nonblocking(false).map_err(|e| e.to_string())?;
    stream.set_nodelay(true).map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(budget))
        .map_err(|e| e.to_string())?;
    write_response(stream, response)?;
    let _ = stream.shutdown(std::net::Shutdown::Write);
    if stream.set_nonblocking(true).is_err() {
        return Ok(());
    }
    let mut buffer = [0_u8; 4096];
    // A byte cutoff can close while the peer is still uploading, resetting
    // the connection before it reads our error. Keep draining until peer
    // close or the deadline, without retaining any rejected payload.
    while started.elapsed() < budget {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(1));
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    Ok(())
}

pub(crate) fn is_control_path(path: &str) -> bool {
    matches!(
        path.split('?').next().unwrap_or(path),
        "/healthz"
            | "/readyz"
            | "/livez"
            | "/health/readiness"
            | "/health/liveliness"
            | "/warmz"
            | "/metrics"
            | "/admin/deploy/quiesce"
            | "/admin/deploy/resume"
            | "/admin/deploy/status"
            | "/admin/deploy/freeze"
            | "/admin/deploy/activate"
            | "/admin/deploy/drain"
            | "/admin/routing"
    )
}

pub(crate) fn serve_connection(
    mut stream: TcpStream,
    state: &Arc<AppState>,
    control_only: bool,
) -> Result<(), String> {
    let _ = stream.set_nodelay(true);
    // Accepted sockets inherit O_NONBLOCK on macOS; restore blocking I/O so
    // the read/write timeouts below (not readiness flags) gate each syscall.
    let _ = stream.set_nonblocking(false);
    stream
        .set_read_timeout(Some(Duration::from_secs(if control_only { 2 } else { 30 })))
        .map_err(|error| error.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(60)))
        .map_err(|error| error.to_string())?;
    let timeouts = if control_only {
        HttpReadTimeouts::control()
    } else {
        state.request_read_timeouts
    };
    let request = match read_request(&mut stream, timeouts) {
        Ok(request) => request,
        Err(error) => {
            let response = match error {
                RequestReadError::Malformed(message) => HttpResponse::error(400, message),
                RequestReadError::Rejected(response) => *response,
            };
            return early_response(&mut stream, response);
        }
    };
    if control_only && !is_control_path(&request.path) {
        return write_response(
            &mut stream,
            HttpResponse::error(404, "route not available on control listener"),
        );
    }
    if !control_only
        && request.method == "GET"
        && request.path.split('?').next() == Some("/admin/live-events")
    {
        if !is_admin(state, &request) {
            return write_response(
                &mut stream,
                HttpResponse::error(401, "authentication required"),
            );
        }
        let cursor = live_event_cursor(&request, &state.live_events);
        return match state.live_events.handoff_stream(stream, cursor) {
            Ok(()) => Ok(()),
            Err(mut stream) => write_response(
                &mut stream,
                live_event_snapshot_response(&state.live_events, cursor),
            ),
        };
    }
    if !control_only && (request.method == "POST" || response_jobs::is_resource(&request.path)) {
        return match inference_connection::try_serve(stream, state, request) {
            Ok(result) => result,
            Err(returned) => {
                let (mut returned_stream, returned_request) = *returned;
                write_response(
                    &mut returned_stream,
                    handle_request(state, returned_request),
                )
            }
        };
    }
    write_response(&mut stream, handle_request(state, request))
}
