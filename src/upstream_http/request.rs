use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn request_impl(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: &[u8],
    timeout_ms: u64,
    connect_timeout_ms: u64,
    limits: Limits,
    mut sink: Option<&mut dyn FnMut(StreamEvent) -> StreamControl>,
) -> Result<Response, Error> {
    if crate::deployment_retirement::interrupted() {
        return Err(Error::DeploymentInterrupted {
            upstream_started: Some(false),
        });
    }
    let mut download_rules = HeaderList(ptr::null_mut());
    if limits.public_download
        && let Some(target) = download::target(url)?
    {
        download_rules.0 = unsafe { curl_slist_append(ptr::null_mut(), target.as_ptr()) };
        if download_rules.0.is_null() {
            return Err(Error::InvalidRequest(
                "could not allocate download address rule".into(),
            ));
        }
    }
    let url = CString::new(url).map_err(|_| Error::InvalidRequest("URL contains NUL".into()))?;
    let method =
        CString::new(method).map_err(|_| Error::InvalidRequest("method contains NUL".into()))?;
    let values = headers
        .iter()
        .map(|(name, value)| CString::new(format!("{name}: {value}")))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| Error::InvalidRequest("header contains NUL".into()))?;
    let mut header_list = HeaderList(ptr::null_mut());
    for header in &values {
        let appended = unsafe { curl_slist_append(header_list.0, header.as_ptr()) };
        if appended.is_null() {
            return Err(Error::InvalidRequest(
                "curl header allocation failed".to_string(),
            ));
        }
        header_list.0 = appended;
    }
    let mut response_body = ReceiveBuffer::new(limits.body_limit);
    let mut response_headers = ReceiveBuffer::new(Some(limits.header_bytes));
    let mut error_buffer = [0 as c_char; CURL_ERROR_SIZE];
    let mut transfer = sink.as_mut().map(|sink| stream::Transfer {
        body: ReceiveBuffer::new(limits.body_limit),
        image_body_prefix: limits.retained_body_bytes,
        relay_sse: limits.relay_sse,
        headers: ReceiveBuffer::new(Some(limits.header_bytes)),
        sink: *sink,
        headers_sent: false,
        client_failed: false,
        upstream_complete: false,
        last_keepalive: std::time::Instant::now() - std::time::Duration::from_secs(15),
        uploaded_bytes: 0,
        downloaded_bytes: 0,
    });
    if let Some(transfer) = &mut transfer {
        transfer.body.retained = limits.retained_body_bytes;
    }
    let mut progress = progress::Progress {
        transfer: transfer
            .as_mut()
            .map(|transfer| transfer as *mut stream::Transfer<'_>),
        interrupted: false,
        upstream_started: None,
    };
    CURL_HANDLE.with(|cell| {
        let handle_owner = cell.borrow_mut();
        let handle = handle_owner.0;
        if handle.is_null() { return Err(Error::InvalidRequest("curl initialization failed".to_string())) }
        unsafe {
            curl_easy_reset(handle);
            curl_easy_setopt(handle, CURLOPT_ERRORBUFFER, error_buffer.as_mut_ptr());
            curl_easy_setopt(handle, CURLOPT_URL, url.as_ptr());
            curl_easy_setopt(handle, CURLOPT_CUSTOMREQUEST, method.as_ptr());
            curl_easy_setopt(handle, CURLOPT_FOLLOWLOCATION, 0 as c_long);
            if limits.public_download {
                download::configure(handle, &download_rules)?;
            }
            if curl_easy_setopt(handle, CURLOPT_SUPPRESS_CONNECT_HEADERS, 1 as c_long) != CURLE_OK {
                return Err(Error::InvalidRequest("curl CONNECT header suppression failed".into()));
            }
            curl_easy_setopt(handle, CURLOPT_NOSIGNAL, 1 as c_long);
            curl_easy_setopt(handle, CURLOPT_ACCEPT_ENCODING, c"".as_ptr());
            curl_easy_setopt(handle, CURLOPT_CONNECTTIMEOUT_MS, connect_timeout_ms as c_long);
            curl_easy_setopt(handle, CURLOPT_TIMEOUT_MS, timeout_ms as c_long);
            curl_easy_setopt(handle, CURLOPT_HTTPHEADER, header_list.0);
            if let Some(transfer) = transfer.as_mut() {
                curl_easy_setopt(handle, CURLOPT_WRITEFUNCTION, stream::body_write as *const c_void);
                curl_easy_setopt(handle, CURLOPT_WRITEDATA, (transfer as *mut stream::Transfer<'_>).cast::<c_void>());
                curl_easy_setopt(handle, CURLOPT_HEADERFUNCTION, stream::header_write as *const c_void);
                curl_easy_setopt(handle, CURLOPT_HEADERDATA, (transfer as *mut stream::Transfer<'_>).cast::<c_void>());
            } else {
                curl_easy_setopt(handle, CURLOPT_WRITEFUNCTION, receive_write as *const c_void);
                curl_easy_setopt(handle, CURLOPT_WRITEDATA, (&mut response_body as *mut ReceiveBuffer).cast::<c_void>());
                curl_easy_setopt(handle, CURLOPT_HEADERFUNCTION, receive_write as *const c_void);
                curl_easy_setopt(handle, CURLOPT_HEADERDATA, (&mut response_headers as *mut ReceiveBuffer).cast::<c_void>());
            }
            progress::configure(handle, &mut progress)?;
            if !body.is_empty() {
                curl_easy_setopt(handle, CURLOPT_POSTFIELDS, body.as_ptr().cast::<c_void>());
                curl_easy_setopt(handle, CURLOPT_POSTFIELDSIZE, body.len() as c_long);
            }
            let status = curl_easy_perform(handle);
            let mut response_code = 0_i64;
            curl_easy_getinfo(handle, CURLINFO_RESPONSE_CODE, &mut response_code);
            let mut effective_url: *mut c_char = ptr::null_mut();
            let effective_url_ok = curl_easy_getinfo(handle, CURLINFO_EFFECTIVE_URL, &mut effective_url) == CURLE_OK;
            let capture = |header_bytes: &[u8], received: &ReceiveBuffer| {
                let mut wire = WireEvidence::capture(response_code as u16, header_bytes, &received.bytes, body.len());
                wire.received_body_bytes = received.received;
                wire.body_complete = status == CURLE_OK;
                if limits.public_download {
                    const REDIRECT_URL: c_int = 0x10001f;
                    let mut redirect: *mut c_char = ptr::null_mut();
                    if curl_easy_getinfo(handle, REDIRECT_URL, &mut redirect) == CURLE_OK && !redirect.is_null() {
                        wire.redirect_url = CStr::from_ptr(redirect).to_str().ok().map(str::to_owned);
                    }
                }
                if limits.retained_body_bytes.is_some() {
                    let final_url = if effective_url_ok && !effective_url.is_null() {
                        CStr::from_ptr(effective_url).to_string_lossy()
                    } else { std::borrow::Cow::Borrowed("") };
                    wire.retain_image_diagnostics(&received.bytes, &final_url);
                }
                wire
            };
            let (response_body, response_headers, client_failed, upstream_complete, transfer_state) = if let Some(transfer) = transfer.as_mut() {
                (&mut transfer.body, &mut transfer.headers, transfer.client_failed, transfer.upstream_complete,
                    Some((transfer.headers_sent, transfer.uploaded_bytes, transfer.downloaded_bytes)))
            } else { (&mut response_body, &mut response_headers, false, false, None) };
            if progress.interrupted && !upstream_complete {
                let upstream_started = if !response_headers.bytes.is_empty() {
                    Some(true)
                } else {
                    progress.upstream_started
                };
                let error = Error::DeploymentInterrupted { upstream_started };
                if limits.retained_body_bytes.is_some() && upstream_started != Some(false) {
                    let wire = capture(&response_headers.bytes, response_body);
                    return Err(Error::Observed { error: Box::new(error), wire: Box::new(wire) });
                }
                return Err(error);
            }
            let observed = |error| {
                if limits.retained_body_bytes.is_none() { return error; }
                let wire = capture(&response_headers.bytes, response_body);
                Error::Observed { error: Box::new(error), wire: Box::new(wire) }
            };
            if let Some(error) = receive_error(response_body, response_headers) { return Err(observed(error)) }
            if client_failed { return Err(observed(Error::ClientWrite)) }
            // StreamControl::Complete is an intentional stop requested by the
            // protocol consumer, not a transport failure. Callback cancellation
            // is not always CURLE_WRITE_ERROR: Apple's libcurl 8.7.1 returned
            // CURLE_RECV_ERROR (56) after forwarding Meta's completed + [DONE].
            // Allocation, header and client write failures remain above; protocol errors are
            // retained by the stream transform. Do not append a second terminal.
            if status != CURLE_OK && !upstream_complete {
                eprintln!("upstream transfer failed: curl={status}, protocol_complete={upstream_complete}, client_failed={client_failed}");
                let mut uploaded_bytes = 0_i64;
                let mut downloaded_bytes = 0_i64;
                curl_easy_getinfo(handle, CURLINFO_SIZE_UPLOAD_T, &mut uploaded_bytes);
                curl_easy_getinfo(handle, CURLINFO_SIZE_DOWNLOAD_T, &mut downloaded_bytes);
                let phase = transport_phase(
                    uploaded_bytes,
                    downloaded_bytes,
                    response_headers.bytes.len(),
                );
                let message = if error_buffer[0] == 0 {
                    CStr::from_ptr(curl_easy_strerror(status)).to_string_lossy().into_owned()
                } else {
                    CStr::from_ptr(error_buffer.as_ptr()).to_string_lossy().into_owned()
                };
                let message = transfer_state.map(|(headers, uploaded, downloaded)| {
                    format!("{message}; upstream_headers={headers}, uploaded_bytes={uploaded}, downloaded_bytes={downloaded}")
                }).unwrap_or_else(|| format!(
                    "{message}; phase={}; uploaded_bytes={}; downloaded_bytes={}",
                    phase.as_str(), uploaded_bytes.max(0), downloaded_bytes.max(0)
                ));
                let message = format!("{message}; {}", connection::diagnostics(handle, connect_timeout_ms));
                if limits.retained_body_bytes.is_none() {
                    let evidence = Some(Box::new(TransportEvidence::capture(
                        capture(&response_headers.bytes, response_body),
                        std::mem::take(&mut response_body.bytes),
                    )));
                    return Err(Error::Transport { code: status, message, phase, evidence });
                }
                return Err(observed(Error::Transport { code: status, message, phase, evidence: None }));
            }
            let wire = capture(&response_headers.bytes, response_body);
            Ok(Response {
                status: response_code as u16,
                content_type: parse_content_type(&response_headers.bytes),
                retry_after: parse_header_value(&response_headers.bytes, "retry-after"),
                wire: Some(wire),
                body: std::mem::take(&mut response_body.bytes),
            })
        }
    })
}
