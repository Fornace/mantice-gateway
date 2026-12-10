use crate::*;

mod chunked;
mod deadline;
pub use deadline::HttpReadTimeouts;
use deadline::ReadDeadline;

pub const MAX_HEADER_BYTES: usize = 64 * 1024;
pub struct HttpRequest {
    pub method: String,
    pub path: String,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

pub struct HttpResponse {
    pub status: u16,
    pub content_type: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}
impl HttpResponse {
    pub fn json(status: u16, value: Json) -> Self {
        Self {
            status,
            content_type: "application/json".to_string(),
            headers: Vec::new(),
            body: value.encode().into_bytes(),
        }
    }
    pub fn error(status: u16, message: impl Into<String>) -> Self {
        Self::json(
            status,
            object([(
                "error",
                object([
                    ("message", Json::string(message.into())),
                    ("type", Json::string("gateway_error")),
                ]),
            )]),
        )
    }
    pub fn text(status: u16, content_type: &str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            content_type: content_type.to_string(),
            headers: Vec::new(),
            body: body.into(),
        }
    }
    pub fn redirect(status: u16, location: impl Into<String>) -> Self {
        let mut response = Self::text(status, "text/plain; charset=utf-8", b"Redirecting".to_vec());
        response
            .headers
            .push(("Location".to_string(), location.into()));
        response
    }
}

pub enum RequestReadError {
    /// Any other malformed-request condition.
    Malformed(String),
    Rejected(Box<HttpResponse>),
}

pub fn read_request(
    stream: &mut TcpStream,
    timeouts: HttpReadTimeouts,
) -> Result<HttpRequest, RequestReadError> {
    read_request_inner(
        stream,
        timeouts,
        None::<fn(&HttpRequest) -> Result<usize, HttpResponse>>,
    )
}

/// Opt in to header-only admission and a decoded body limit in bytes. Admission
/// runs once after parsing the headers, before body reads or `100 Continue`.
/// The callback sees an empty body; returning a response rejects the request.
pub fn read_request_with_admission(
    stream: &mut TcpStream,
    timeouts: HttpReadTimeouts,
    admit: impl FnOnce(&HttpRequest) -> Result<usize, HttpResponse>,
) -> Result<HttpRequest, RequestReadError> {
    read_request_inner(stream, timeouts, Some(admit))
}

fn read_request_inner(
    stream: &mut TcpStream,
    timeouts: HttpReadTimeouts,
    admit: Option<impl FnOnce(&HttpRequest) -> Result<usize, HttpResponse>>,
) -> Result<HttpRequest, RequestReadError> {
    let malformed = |message: &str| RequestReadError::Malformed(message.to_string());
    let mut buffer = Vec::with_capacity(8192);
    let mut temporary = [0_u8; 8192];
    let header_deadline = ReadDeadline::new(
        timeouts.header,
        "request header timeout: intake deadline exceeded",
    );
    let header_end = loop {
        let scan_start = buffer.len().saturating_sub(3);
        let read = if admit.is_some() {
            read_header_bytes(
                stream,
                &header_deadline,
                &buffer[scan_start..],
                &mut temporary,
            )
        } else {
            header_deadline.read(stream, &mut temporary)
        }
        .map_err(|error| header_deadline.error(error))?;
        if read == 0 {
            return Err(malformed("client closed before request"));
        }
        buffer.extend_from_slice(&temporary[..read]);
        if let Some(index) = find_bytes(&buffer[scan_start..], b"\r\n\r\n") {
            let index = scan_start + index;
            if index + 4 > MAX_HEADER_BYTES {
                return Err(malformed("request headers too large"));
            }
            break index + 4;
        }
        if buffer.len() >= MAX_HEADER_BYTES {
            return Err(malformed("request headers too large"));
        }
    };
    let header = std::str::from_utf8(&buffer[..header_end])
        .map_err(|_| malformed("invalid HTTP headers"))?;
    let mut lines = header.split("\r\n");
    let mut parts = lines
        .next()
        .ok_or_else(|| malformed("missing request line"))?
        .split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| malformed("missing method"))?
        .to_string();
    let path = parts
        .next()
        .ok_or_else(|| malformed("missing path"))?
        .to_string();
    let version = parts
        .next()
        .ok_or_else(|| malformed("missing HTTP version"))?;
    if !matches!(version, "HTTP/1.0" | "HTTP/1.1") || parts.next().is_some() {
        return Err(malformed("unsupported HTTP request version or line"));
    }
    let mut headers: HashMap<String, String> = HashMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim().to_ascii_lowercase();
            if name == "transfer-encoding" && headers.contains_key(&name) {
                return Err(malformed("duplicate Transfer-Encoding headers"));
            }
            if name == "content-length" && headers.get(&name).is_some_and(|old| old != value.trim())
            {
                return Err(malformed("conflicting Content-Length headers"));
            }
            if name == session_scope::HEADER && headers.contains_key(&name) {
                // Keep ambiguity visible to session isolation; never silently
                // choose the last of several singleton session identifiers.
                let previous = headers.get_mut(&name).expect("existing header");
                previous.push_str(", ");
                previous.push_str(value.trim());
            } else {
                headers.insert(name, value.trim().to_string());
            }
        }
    }
    let chunked = match headers.get("transfer-encoding") {
        None => false,
        Some(value) if value.eq_ignore_ascii_case("chunked") => true,
        Some(_) => return Err(malformed("unsupported request Transfer-Encoding")),
    };
    if chunked && headers.contains_key("content-length") {
        return Err(malformed("Transfer-Encoding conflicts with Content-Length"));
    }
    if chunked && version != "HTTP/1.1" {
        return Err(malformed("Transfer-Encoding requires HTTP/1.1"));
    }
    let content_length = match headers.get("content-length") {
        None => 0,
        Some(value) if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) => {
            value
                .parse::<usize>()
                .map_err(|_| malformed("invalid Content-Length"))?
        }
        Some(_) => return Err(malformed("invalid Content-Length")),
    };
    let mut request = HttpRequest {
        method,
        path,
        headers,
        body: Vec::new(),
    };
    let body_limit = admit
        .map(|admit| admit(&request))
        .transpose()
        .map_err(|r| RequestReadError::Rejected(Box::new(r)))?;
    if body_limit.is_some_and(|limit| content_length > limit) {
        return Err(body_too_large());
    }
    if chunked {
        continue_if_expected(stream, &request)?;
        request.body = chunked::read(stream, buffer.split_off(header_end), timeouts, body_limit)?;
        request.headers.remove("transfer-encoding");
        request.headers.remove("trailer");
        request
            .headers
            .insert("content-length".into(), request.body.len().to_string());
        return Ok(request);
    }
    let request_end = header_end
        .checked_add(content_length)
        .ok_or_else(|| malformed("Content-Length cannot be represented in request buffer"))?;
    let unavailable = || {
        RequestReadError::Rejected(Box::new(HttpResponse::error(
            503,
            "request buffer unavailable",
        )))
    };
    // Reserve the announced body once. Growing by doubling would push a
    // dozen multi-megabyte reallocations per large request through the
    // allocator, which is what fragments glibc arenas (see malloc_policy.rs).
    buffer
        .try_reserve_exact(request_end.saturating_sub(buffer.len()))
        .map_err(|_| unavailable())?;
    let deadline = ReadDeadline::new(
        timeouts.body,
        "request upload timeout: intake deadline exceeded",
    );
    continue_if_expected(stream, &request)?;
    while buffer.len() < request_end {
        let remaining = (request_end - buffer.len()).min(temporary.len());
        let read = deadline
            .read(stream, &mut temporary[..remaining])
            .map_err(|error| deadline.error(error))?;
        if read == 0 {
            return Err(malformed("short request body"));
        }
        buffer.try_reserve(read).map_err(|_| unavailable())?;
        buffer.extend_from_slice(&temporary[..read]);
    }
    buffer.copy_within(header_end..request_end, 0);
    buffer.truncate(content_length);
    request.body = buffer;
    Ok(request)
}

// Peek at most one scratch buffer, then consume only header bytes. A delimiter
// spanning two reads can start anywhere in the previous three bytes.
fn read_header_bytes(
    stream: &mut TcpStream,
    deadline: &ReadDeadline,
    suffix: &[u8],
    scratch: &mut [u8],
) -> std::io::Result<usize> {
    let count = loop {
        stream.set_read_timeout(Some(deadline.remaining()?))?;
        match stream.peek(scratch) {
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            result => break result?,
        }
    };
    let delimiter = b"\r\n\r\n";
    let end = (1..=suffix.len())
        .rev()
        .find_map(|overlap| {
            (suffix.ends_with(&delimiter[..overlap])
                && scratch[..count].starts_with(&delimiter[overlap..]))
            .then_some(delimiter.len() - overlap)
        })
        .or_else(|| find_bytes(&scratch[..count], delimiter).map(|i| i + delimiter.len()))
        .unwrap_or(count);
    let mut consumed = 0;
    while consumed < end {
        let read = deadline.read(stream, &mut scratch[consumed..end])?;
        if read == 0 {
            return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof));
        }
        consumed += read;
    }
    Ok(consumed)
}

fn body_too_large() -> RequestReadError {
    RequestReadError::Rejected(Box::new(HttpResponse::error(413, "request body too large")))
}

fn continue_if_expected(
    stream: &mut TcpStream,
    request: &HttpRequest,
) -> Result<(), RequestReadError> {
    if let Some(expect) = request.headers.get("expect") {
        if !expect.eq_ignore_ascii_case("100-continue") {
            return Err(RequestReadError::Rejected(Box::new(HttpResponse::error(
                417,
                "unsupported expectation",
            ))));
        }
        stream
            .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
            .map_err(|error| RequestReadError::Malformed(error.to_string()))?;
    }
    Ok(())
}

pub fn write_response(stream: &mut TcpStream, response: HttpResponse) -> Result<(), String> {
    let bodyless = response.status == 304;
    let mut header = if bodyless {
        format!(
            "HTTP/1.1 {} {}\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\n",
            response.status,
            status_reason(response.status),
        )
    } else {
        format!(
            "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\n",
            response.status,
            status_reason(response.status),
            response.content_type,
            response.body.len()
        )
    };
    for (name, value) in response.headers {
        header.push_str(&format!("{name}: {value}\r\n"));
    }
    header.push_str("\r\n");
    if bodyless {
        return stream
            .write_all(header.as_bytes())
            .map_err(|error| error.to_string());
    }
    // Keep small errors in one write. A header-only first packet followed by
    // immediate close can otherwise lose the body when unread input resets TCP.
    if response.body.len() <= 16 * 1024 {
        let mut bytes = header.into_bytes();
        bytes.extend_from_slice(&response.body);
        return stream.write_all(&bytes).map_err(|error| error.to_string());
    }
    stream
        .write_all(header.as_bytes())
        .and_then(|_| stream.write_all(&response.body))
        .map_err(|error| error.to_string())
}

pub fn status_reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        413 => "Content Too Large",
        408 => "Request Timeout",
        417 => "Expectation Failed",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Response",
    }
}
