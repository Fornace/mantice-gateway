use super::*;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::PathBuf;

pub(crate) fn configured_dir() -> PathBuf {
    if let Ok(value) = env::var("MANTICE_BATCH_FILES_DIR") {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Ok(db_path) = env::var("DATABASE_PATH") {
        if let Some(parent) = std::path::Path::new(db_path.trim()).parent() {
            if !parent.as_os_str().is_empty() {
                return parent.join("batch-files");
            }
        }
    }
    PathBuf::from("batch-files")
}

fn directory() -> BatchResult<PathBuf> {
    let path = configured_dir();
    fs::create_dir_all(&path)?;
    let metadata = fs::symlink_metadata(&path)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err("batch file directory must be a real directory"
            .to_string()
            .into());
    }
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
    Ok(path)
}
pub(super) fn save(
    db: &Database,
    owner: &str,
    id: &str,
    filename: &str,
    purpose: &str,
    bytes: &[u8],
) -> BatchResult<Json> {
    let digest = sha256_hex(bytes);
    let dir = directory()?;
    let target = dir.join(id);
    let temporary = dir.join(resource_id("upload")?);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    match fs::hard_link(&temporary, &target) {
        Ok(()) => (),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            if fs::symlink_metadata(&target)?.file_type().is_symlink()
                || sha256_hex(&fs::read(&target)?) != digest
            {
                return Err("batch file identity already has different bytes"
                    .to_string()
                    .into());
            }
        }
        Err(error) => return Err(error.into()),
    }
    fs::remove_file(temporary)?;
    fs::File::open(&dir)?.sync_all()?;
    let connection = db.connect()?;
    connection.exec("PRAGMA synchronous=FULL")?;
    let mut insert = connection.prepare(
        "INSERT OR IGNORE INTO batch_files(id,owner,filename,purpose,bytes,sha256,created_at) VALUES(?,?,?,?,?,?,?)")?;
    for (i, value) in [id, owner, filename, purpose].iter().enumerate() {
        insert.bind_text(i as i32 + 1, value)?;
    }
    insert.bind_i64(5, bytes.len() as i64)?;
    insert.bind_text(6, &digest)?;
    insert.bind_i64(7, unix_seconds() as i64)?;
    insert.done()?;
    drop(insert);
    let info = metadata(db, owner, id)?;
    if info.get("sha256").and_then(Json::as_str) != Some(digest.as_str())
        || info.get("purpose").and_then(Json::as_str) != Some(purpose)
    {
        return Err("batch file metadata does not bind its bytes"
            .to_string()
            .into());
    }
    Ok(info)
}
pub(super) fn metadata(db: &Database, owner: &str, id: &str) -> BatchResult<Json> {
    let connection = db.connect()?;
    let mut row = connection.prepare(
        "SELECT filename,purpose,bytes,sha256,created_at FROM batch_files WHERE id=? AND owner=?",
    )?;
    row.bind_text(1, id)?;
    row.bind_text(2, owner)?;
    if row.step()? != SQLITE_ROW {
        return Err(missing());
    }
    Ok(object([
        ("id", Json::string(id)),
        ("object", Json::string("file")),
        ("filename", Json::string(row.text(0))),
        ("purpose", Json::string(row.text(1))),
        ("bytes", Json::number(row.integer(2))),
        ("sha256", Json::string(row.text(3))),
        ("created_at", Json::number(row.integer(4))),
    ]))
}
pub(super) fn content(db: &Database, owner: &str, id: &str) -> BatchResult<Vec<u8>> {
    let info = metadata(db, owner, id)?;
    let path = directory()?.join(id);
    if fs::symlink_metadata(&path)?.file_type().is_symlink() {
        return Err("batch file is a symlink".to_string().into());
    }
    let bytes = fs::read(path)?;
    if Some(bytes.len() as u64) != info.get("bytes").and_then(Json::as_u64)
        || info.get("sha256").and_then(Json::as_str) != Some(sha256_hex(&bytes).as_str())
    {
        return Err("batch file size or SHA-256 mismatch".to_string().into());
    }
    Ok(bytes)
}
pub(super) fn upload(db: &Database, owner: &str, request: &HttpRequest) -> BatchResult<Json> {
    let mime = request
        .headers
        .get("content-type")
        .ok_or_else(|| invalid("multipart content type required"))?;
    let parts = parse_multipart(&request.body, mime).map_err(invalid)?;
    if parts.len() != 2
        || parts.iter().filter(|p| p.name == "file").count() != 1
        || parts.iter().filter(|p| p.name == "purpose").count() != 1
    {
        return Err(invalid("exactly one file and one purpose are required"));
    }
    let purpose = parts
        .iter()
        .find(|p| p.name == "purpose")
        .expect("validated purpose");
    if purpose.data != b"batch" {
        return Err(invalid("purpose must be batch"));
    }
    let file = parts
        .iter()
        .find(|p| p.name == "file")
        .expect("validated file");
    let filename = file
        .filename
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid("filename required"))?;
    std::str::from_utf8(&file.data).map_err(|_| invalid("batch input must be UTF-8 JSONL"))?;
    save(
        db,
        owner,
        &resource_id("file")?,
        filename,
        "batch",
        &file.data,
    )
}
