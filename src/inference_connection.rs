use std::io::Write;
use std::net::TcpStream;
use std::sync::Arc;

use crate::*;

pub(super) fn try_serve(
    mut stream: TcpStream,
    state: &Arc<AppState>,
    request: HttpRequest,
) -> Result<Result<(), String>, Box<(TcpStream, HttpRequest)>> {
    let path = request.path.split('?').next().unwrap_or(&request.path);
    let canonical = canonical_api_path(path).to_string();
    let resource = response_jobs::is_resource(path);
    let direct_shape = matches!(
        canonical.as_str(),
        "/v1/chat/completions" | "/v1/responses" | "/v1/messages"
    ) || resource;
    if !direct_shape {
        return Err(Box::new((stream, request)));
    }
    let authentication = if resource {
        response_jobs::authenticate(state, &request)
    } else {
        authenticate_api_principal(state, &request)
    };
    let principal = match authentication {
        Ok(token) => token,
        Err(response) => return Ok(write_response(&mut stream, response)),
    };
    let mut committed = false;
    let mut relay = |status: u16, content_type: &str, bytes: &[u8]| {
        // Internal liveness probe: no headers, writes, or FIN interpretation.
        // A write-side half-close still permits the client to receive a reply.
        if status == 0 {
            return matches!(stream.take_error(), Ok(None));
        }
        if !committed {
            let header = format!(
                "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\nCache-Control: no-cache\r\nX-Accel-Buffering: no\r\nX-Content-Type-Options: nosniff\r\n\r\n",
                status,
                status_reason(status),
                content_type,
            );
            if stream.write_all(header.as_bytes()).is_err() {
                return false;
            }
            committed = true;
        }
        if bytes.is_empty() {
            return stream.flush().is_ok();
        }
        let chunk = format!("{:X}\r\n", bytes.len());
        stream
            .write_all(chunk.as_bytes())
            .and_then(|_| stream.write_all(bytes))
            .and_then(|_| stream.write_all(b"\r\n"))
            .and_then(|_| stream.flush())
            .is_ok()
    };
    let response = if resource {
        let response =
            response_jobs::handle_resource(state, &request, &principal, &mut Some(&mut relay));
        (response.status != 0).then_some(response)
    } else {
        inference_entry::handle_stream(state, request, &canonical, principal, &mut relay)
    };
    if let Some(response) = response {
        return Ok(write_response(&mut stream, response));
    }
    if committed {
        let _ = stream.write_all(b"0\r\n\r\n");
    }
    Ok(Ok(()))
}
