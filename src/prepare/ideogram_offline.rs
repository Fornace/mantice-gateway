//! Offline producer diagnostic: prepare exact multipart bytes without transport.
use crate::*;

pub(crate) fn prepare_ideogram_edit_file(arguments: &[String]) -> Result<(), String> {
    let [input, content_type, output] = arguments else {
        return Err("usage: mantice --prepare-ideogram-edit INPUT CONTENT_TYPE OUTPUT".into());
    };
    if std::path::Path::new(output).exists() {
        return Err("offline output already exists; retain prior evidence".into());
    }
    let raw = fs::read(input).map_err(|error| format!("read multipart: {error}"))?;
    let canonical = prepare_media_multipart(&raw, content_type, true)?;
    let upstream = ideogram_image_edit(&canonical)?;
    let wire = upstream.encode().into_bytes();
    let mut file = fs::OpenOptions::new();
    file.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        file.mode(0o600);
    }
    file.open(output)
        .and_then(|mut file| file.write_all(&wire))
        .map_err(|error| format!("write prepared JSON: {error}"))?;
    println!(
        "offline Ideogram production preparation: {} bytes SHA256 {}",
        wire.len(),
        sha256_hex(&wire)
    );
    Ok(())
}
