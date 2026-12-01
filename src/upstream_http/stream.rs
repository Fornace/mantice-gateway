use std::{
    ffi::{c_char, c_int, c_void},
    time::{Duration, Instant},
};

use super::{ReceiveBuffer, StreamControl, StreamEvent, parse_content_type, parse_status};

// libcurl invokes progress roughly once per second while idle. Poll the sink
// on that cadence; the protocol layer decides when to emit client heartbeats.
const STREAM_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(1);

pub(super) struct Transfer<'a> {
    pub body: ReceiveBuffer,
    pub image_body_prefix: Option<usize>,
    pub relay_sse: bool,
    pub headers: ReceiveBuffer,
    pub sink: &'a mut dyn FnMut(StreamEvent) -> StreamControl,
    pub headers_sent: bool,
    pub client_failed: bool,
    pub upstream_complete: bool,
    pub last_keepalive: Instant,
    pub uploaded_bytes: u64,
    pub downloaded_bytes: u64,
}

pub(super) unsafe extern "C" fn progress(
    user: *mut c_void,
    _: i64,
    downloaded: i64,
    _: i64,
    uploaded: i64,
) -> c_int {
    let transfer = unsafe { &mut *user.cast::<Transfer<'_>>() };
    transfer.downloaded_bytes = transfer.downloaded_bytes.max(downloaded.max(0) as u64);
    transfer.uploaded_bytes = transfer.uploaded_bytes.max(uploaded.max(0) as u64);
    if transfer.last_keepalive.elapsed() < STREAM_HEARTBEAT_INTERVAL {
        return 0;
    }
    transfer.last_keepalive = Instant::now();
    match (transfer.sink)(StreamEvent::KeepAlive) {
        StreamControl::Continue => 0,
        StreamControl::Complete => {
            transfer.upstream_complete = true;
            1
        }
        StreamControl::Abort => {
            transfer.client_failed = true;
            1
        }
    }
}

pub(super) unsafe extern "C" fn body_write(
    data: *mut c_char,
    size: usize,
    count: usize,
    user: *mut c_void,
) -> usize {
    let transfer = unsafe { &mut *user.cast::<Transfer<'_>>() };
    let Some(length) = size.checked_mul(count) else {
        transfer.body.allocation_failed = true;
        return 0;
    };
    let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), length) };
    if !transfer.body.push(bytes) {
        return 0;
    }
    let mut chunk = Vec::new();
    if chunk.try_reserve_exact(bytes.len()).is_err() {
        transfer.body.allocation_failed = true;
        return 0;
    }
    chunk.extend_from_slice(bytes);
    match (transfer.sink)(StreamEvent::Data(chunk)) {
        StreamControl::Continue => length,
        StreamControl::Complete => {
            transfer.upstream_complete = true;
            0
        }
        StreamControl::Abort => {
            transfer.client_failed = true;
            0
        }
    }
}

pub(super) unsafe extern "C" fn header_write(
    data: *mut c_char,
    size: usize,
    count: usize,
    user: *mut c_void,
) -> usize {
    let transfer = unsafe { &mut *user.cast::<Transfer<'_>>() };
    let Some(length) = size.checked_mul(count) else {
        transfer.headers.exceeded = true;
        return 0;
    };
    let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), length) };
    if !transfer.headers.push(bytes) {
        return 0;
    }
    // A later response block replaces earlier interim/authentication metadata.
    // CONNECT blocks are suppressed by the owning curl request configuration.
    if bytes.starts_with(b"HTTP/") {
        transfer.headers_sent = false;
    }
    if !transfer.headers_sent && (bytes == b"\r\n" || bytes == b"\n") {
        let status = parse_status(&transfer.headers.bytes);
        // libcurl reports every header block, including 100 Continue on large
        // uploads and 103 Early Hints. Neither is the response whose body is
        // streamed. Latching a 1xx here makes the caller discard the later 2xx
        // body and falsely report an empty completion.
        if (100..200).contains(&status) {
            return length;
        }
        if let Some(prefix) = transfer.image_body_prefix {
            transfer.body.retained = (200..300).contains(&status).then_some(prefix);
        }
        let content_type = parse_content_type(&transfer.headers.bytes);
        if transfer.relay_sse
            && (200..300).contains(&status)
            && super::is_sse_content_type(&content_type)
        {
            transfer.body.retained = Some(0);
            transfer.body.limit = None;
        }
        transfer.headers_sent = true;
        match (transfer.sink)(StreamEvent::Headers {
            status,
            content_type,
        }) {
            StreamControl::Continue => {}
            StreamControl::Complete => {
                transfer.upstream_complete = true;
                return 0;
            }
            StreamControl::Abort => {
                transfer.client_failed = true;
                return 0;
            }
        }
    }
    length
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_records_wire_bytes_without_emitting_extra_data() {
        let mut sink = |_| StreamControl::Continue;
        let mut transfer = Transfer {
            body: ReceiveBuffer::new(None),
            image_body_prefix: None,
            relay_sse: false,
            headers: ReceiveBuffer::new(Some(1_024)),
            sink: &mut sink,
            headers_sent: false,
            client_failed: false,
            upstream_complete: false,
            last_keepalive: Instant::now(),
            uploaded_bytes: 0,
            downloaded_bytes: 0,
        };
        unsafe { progress((&mut transfer as *mut Transfer<'_>).cast(), 0, 17, 0, 11) };
        assert_eq!(transfer.downloaded_bytes, 17);
        assert_eq!(transfer.uploaded_bytes, 11);
    }
}
