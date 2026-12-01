//! Admit only regular files and directories in the portable ustar format.
//! No links, special files, PAX overrides, GNU long names, or sparse metadata.
use std::{
    io::Read,
    path::Path,
    process::{Command, Stdio},
};

pub(super) fn relative(path: &str) -> bool {
    !path.is_empty()
        && path.split('/').all(|segment| {
            !matches!(segment, "" | "." | "..")
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        })
}

fn field(bytes: &[u8]) -> Result<&str, String> {
    let (value, padding) =
        bytes.split_at(bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len()));
    if padding.iter().any(|b| *b != 0) {
        return Err("invalid tar string padding".into());
    }
    std::str::from_utf8(value).map_err(|_| "invalid tar string".into())
}

fn check(mut tar: impl Read) -> Result<(), String> {
    let mut total = 0;
    let mut entries = 0;
    let mut seen = std::collections::BTreeSet::new();
    let mut header = [0; 512];
    loop {
        tar.read_exact(&mut header)
            .map_err(|_| "truncated tar header")?;
        if header.iter().all(|b| *b == 0) {
            tar.read_exact(&mut header)
                .map_err(|_| "truncated tar terminator")?;
            if header.iter().any(|b| *b != 0) {
                return Err("invalid tar terminator".into());
            }
            // Validate the remaining padding and the gzip checksum via EOF.
            let mut tail = [0; 4096];
            loop {
                let size = tar
                    .read(&mut tail)
                    .map_err(|_| "could not read tar padding")?;
                if size == 0 {
                    return Ok(());
                }
                total += size as u64;
                if total > 512 * 1024 * 1024 || tail[..size].iter().any(|b| *b != 0) {
                    return Err("invalid tar padding".into());
                }
            }
        }
        entries += 1;
        if entries > 4096
            || &header[257..265] != b"ustar\x0000"
            || !matches!(header[156], 0 | b'0' | b'5')
        {
            return Err(
                "plugin archives must use ustar with regular files and directories only".into(),
            );
        }
        let prefix = field(&header[345..500])?;
        let name = field(&header[..100])?;
        let name = if prefix.is_empty() {
            name.to_string()
        } else {
            format!("{prefix}/{name}")
        };
        let name = if header[156] == b'5' {
            name.strip_suffix('/').unwrap_or(&name)
        } else {
            &name
        };
        if !relative(name) || !seen.insert(name.to_string()) {
            return Err("unsafe or duplicate tar path".into());
        }
        let size = u64::from_str_radix(field(&header[124..136])?.trim(), 8)
            .map_err(|_| "invalid tar size")?;
        if size > 512 * 1024 * 1024 || (header[156] == b'5' && size != 0) {
            return Err("invalid tar entry size".into());
        }
        let padded = size.div_ceil(512) * 512;
        total += padded + 512;
        if total > 512 * 1024 * 1024 {
            return Err("expanded plugin archive is too large".into());
        }
        if std::io::copy(&mut tar.by_ref().take(padded), &mut std::io::sink()).ok() != Some(padded)
        {
            return Err("truncated tar entry".into());
        }
    }
}

pub(super) fn extract(archive: &Path, destination: &Path) -> Result<(), String> {
    let mut gzip = Command::new("gzip")
        .args(["-dc", "--"])
        .arg(archive)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("start gzip: {e}"))?;
    let validated = check(gzip.stdout.take().expect("gzip stdout"));
    if validated.is_err() {
        let _ = gzip.kill();
    }
    let status = gzip.wait().map_err(|e| format!("wait for gzip: {e}"))?;
    validated?;
    if !status.success() {
        return Err("invalid plugin gzip archive".into());
    }
    let status = Command::new("tar")
        .args(["--no-same-owner", "--no-same-permissions", "-xzf"])
        .arg(archive)
        .arg("-C")
        .arg(destination)
        .env_remove("TAR_OPTIONS")
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("start tar: {e}"))?;
    if !status.success() {
        return Err("could not extract plugin archive".into());
    }
    Ok(())
}
