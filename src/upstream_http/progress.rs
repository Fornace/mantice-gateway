//! One progress callback covers buffered and streaming client requests.
use super::*;

pub(super) struct Progress<'a> {
    pub transfer: Option<*mut stream::Transfer<'a>>,
    pub interrupted: bool,
    pub upstream_started: Option<bool>,
}

pub(super) unsafe fn configure(
    handle: *mut Curl,
    progress: &mut Progress<'_>,
) -> Result<(), Error> {
    for status in unsafe {
        [
            curl_easy_setopt(handle, CURLOPT_NOPROGRESS, 0 as c_long),
            curl_easy_setopt(handle, CURLOPT_XFERINFOFUNCTION, poll as *const c_void),
            curl_easy_setopt(
                handle,
                CURLOPT_XFERINFODATA,
                (progress as *mut Progress<'_>).cast::<c_void>(),
            ),
        ]
    } {
        if status != CURLE_OK {
            return Err(Error::InvalidRequest(format!(
                "curl retirement progress setup: {status}"
            )));
        }
    }
    Ok(())
}

unsafe extern "C" fn poll(
    user: *mut c_void,
    total_download: i64,
    downloaded: i64,
    total_upload: i64,
    uploaded: i64,
) -> c_int {
    let progress = unsafe { &mut *user.cast::<Progress<'_>>() };
    if uploaded > 0 || downloaded > 0 {
        progress.upstream_started = Some(true);
    }
    // A consumed protocol terminal wins over retirement: never append another terminal.
    if progress
        .transfer
        .is_some_and(|transfer| unsafe { (*transfer).upstream_complete })
    {
        return 1;
    }
    if crate::deployment_retirement::interrupted() {
        progress.interrupted = true;
        return 1;
    }
    progress.transfer.map_or(0, |transfer| unsafe {
        stream::progress(
            transfer.cast(),
            total_download,
            downloaded,
            total_upload,
            uploaded,
        )
    })
}
