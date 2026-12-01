use super::*;
#[cfg(unix)]
use std::os::unix::{
    fs::{DirBuilderExt, PermissionsExt},
    process::CommandExt,
};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

const MAX_BINARY: usize = 160 * 1024 * 1024;

pub(super) fn platform() -> &'static str {
    match (env::consts::OS, env::consts::ARCH) {
        ("linux", "x86_64") => "linux-x86_64",
        ("linux", "aarch64") => "linux-aarch64",
        ("macos", "aarch64") => "macos-aarch64",
        ("macos", "x86_64") => "macos-x86_64",
        _ => "unsupported",
    }
}

pub(super) fn directory(db: &Database, id: &str) -> Result<PathBuf, String> {
    repo::id(id)?;
    let root = env::var_os("MANTICE_DATA_DIR")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| Path::new(db.path.as_str()).parent().map(Path::to_path_buf))
        .unwrap_or_default();
    let root = if root.is_absolute() {
        root
    } else {
        env::current_dir().map_err(io)?.join(root)
    };
    Ok(root.join("plugins").join(id))
}

pub(super) fn remove(db: &Database, id: &str) -> Result<(), String> {
    remove_dir(&directory(db, id)?)
}

fn remove_dir(path: &Path) -> Result<(), String> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io(error)),
    }
}

fn io(error: std::io::Error) -> String {
    format!("plugin filesystem or process: {error}")
}

fn private_dir(path: &Path) -> Result<(), String> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    builder.recursive(true).create(path).map_err(io)
}

pub(super) fn binary(manifest: &Json) -> Option<&Json> {
    manifest.get("runtime")?.get("binaries")?.get(platform())
}

pub(super) fn download(
    db: &Database,
    row: &mut store::Installed,
    asset: &Json,
    limits: UpstreamHttpLimits,
) -> Result<(), String> {
    let url = text(asset, "url");
    let sha = repo::digest(text(asset, "sha256"))?;
    let path = url.split('?').next().unwrap_or(url);
    let archived = path.ends_with(".tar.gz") || path.ends_with(".tgz");
    let entry = if archived {
        text(asset, "entry")
    } else {
        "server"
    };
    if !archive::relative(entry) {
        return Err("unsafe or missing plugin archive entry".into());
    }
    let bytes = client::download(url, limits, MAX_BINARY)?;
    verify(&bytes, sha)?;
    let dir = directory(db, &row.id)?;
    private_dir(&dir)?;
    fs::write(
        dir.join(if archived {
            "release.tar.gz"
        } else {
            "release"
        }),
        bytes,
    )
    .map_err(io)?;
    row.binary_path = if archived {
        format!("archive/{entry}")
    } else {
        entry.into()
    };
    row.binary_sha256 = sha.to_ascii_lowercase();
    Ok(())
}

fn verify(bytes: &[u8], sha: &str) -> Result<(), String> {
    if !sha256_hex(bytes).eq_ignore_ascii_case(repo::digest(sha)?) {
        return Err("plugin binary SHA-256 mismatch".into());
    }
    Ok(())
}

pub(super) struct RunningChild {
    child: Child,
    directory: PathBuf,
}

impl RunningChild {
    pub fn exited(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for RunningChild {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            unsafe extern "C" {
                fn kill(pid: c_int, sig: c_int) -> c_int;
            }
            let group = -(self.child.id() as c_int);
            // A companion in the same process group receives shutdown as well.
            unsafe { kill(group, 15) };
            let deadline = Instant::now() + Duration::from_millis(500);
            while Instant::now() < deadline && unsafe { kill(group, 0) } == 0 {
                let _ = self.child.try_wait();
                thread::sleep(Duration::from_millis(20));
            }
            unsafe { kill(group, 9) };
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Err(error) = remove_dir(&self.directory) {
            eprintln!("plugin cleanup: {error}");
        }
    }
}

fn spawn(
    db: &Database,
    row: &store::Installed,
) -> Result<(client::Endpoint, RunningChild), String> {
    let dir = directory(db, &row.id)?;
    let data = dir.join("data");
    private_dir(&data)?;
    let secret = secure_random::secret()?;
    let run = dir.join(format!("run-{}", &secret[..16]));
    private_dir(&run)?;
    match launch(&dir, &run, &data, row, &secret) {
        Ok((endpoint, child)) => Ok((
            endpoint,
            RunningChild {
                child,
                directory: run,
            },
        )),
        Err(error) => {
            let _ = remove_dir(&run);
            Err(error)
        }
    }
}

fn launch(
    dir: &Path,
    run: &Path,
    data: &Path,
    row: &store::Installed,
    secret: &str,
) -> Result<(client::Endpoint, Child), String> {
    let archived = row.binary_path.starts_with("archive/");
    if !archive::relative(&row.binary_path) {
        return Err("invalid installed binary path".into());
    }
    let release = dir.join(if archived {
        "release.tar.gz"
    } else {
        "release"
    });
    let bytes = fs::File::open(&release).map_err(io)?;
    let mut release_bytes = Vec::new();
    bytes
        .take(MAX_BINARY as u64 + 1)
        .read_to_end(&mut release_bytes)
        .map_err(io)?;
    if release_bytes.len() > MAX_BINARY {
        return Err("plugin release is too large".into());
    }
    verify(&release_bytes, &row.binary_sha256)?;
    let executable = run.join(&row.binary_path);
    if archived {
        let archive = run.join("release.tar.gz");
        fs::write(&archive, release_bytes).map_err(io)?;
        let output = run.join("archive");
        private_dir(&output)?;
        archive::extract(&archive, &output)?;
        fs::remove_file(archive).map_err(io)?;
        if !executable.is_file() {
            return Err("plugin archive entry is not a file".into());
        }
    } else {
        fs::write(&executable, release_bytes).map_err(io)?;
    }
    #[cfg(unix)]
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).map_err(io)?;
    let listener = TcpListener::bind("127.0.0.1:0").map_err(io)?;
    let port = listener.local_addr().map_err(io)?.port();
    let endpoint = client::Endpoint::new(&format!("http://127.0.0.1:{port}"), secret, false)?;
    let mut command = Command::new(&executable);
    command
        .env_clear()
        .env("PORT", port.to_string())
        .env("HOST", "127.0.0.1")
        .env("MANTICE_PLUGIN_SECRET", secret)
        .env("MANTICE_PLUGIN_DATA_DIR", data)
        .env("NO_PROXY", "127.0.0.1")
        .current_dir(executable.parent().expect("plugin binary parent"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for key in ["PATH", "LANG", "LC_ALL", "TZ"] {
        if let Some(value) = env::var_os(key) {
            command.env(key, value);
        }
    }
    #[cfg(unix)]
    command.process_group(0);
    drop(listener);
    Ok((endpoint, command.spawn().map_err(io)?))
}

pub(super) fn start(
    db: &Database,
    row: &store::Installed,
    limits: UpstreamHttpLimits,
) -> Result<(client::Endpoint, Json, Option<RunningChild>), String> {
    let (endpoint, child) = match row.mode.as_str() {
        "binary" => {
            start_native(db, row, limits).map(|(endpoint, child)| (endpoint, Some(child)))?
        }
        "remote" | "oci" => {
            let endpoint = client::Endpoint::new(&row.endpoint_url, &row.auth_token, true)?;
            if !endpoint.healthy(limits, 1_000) {
                return Err("remote plugin health check failed".into());
            }
            (endpoint, None)
        }
        _ => return Err("unsupported installed plugin mode".into()),
    };
    let manifest = endpoint.manifest(limits, 3_000)?;
    if !row.id.is_empty() && text(&manifest, "id") != row.id {
        return Err("plugin server returned a different manifest ID".into());
    }
    Ok((endpoint, manifest, child))
}

fn start_native(
    db: &Database,
    row: &store::Installed,
    limits: UpstreamHttpLimits,
) -> Result<(client::Endpoint, RunningChild), String> {
    // The port can be taken between releasing our reservation and the child
    // binding it. Try a new reservation if the spawned child never gets ready.
    let mut error = String::new();
    for _ in 0..3 {
        let (endpoint, mut child) = spawn(db, row)?;
        match wait_native(&endpoint, &mut child, limits) {
            Ok(()) => return Ok((endpoint, child)),
            Err(failure) => error = failure,
        }
    }
    Err(error)
}

fn wait_native(
    endpoint: &client::Endpoint,
    child: &mut RunningChild,
    limits: UpstreamHttpLimits,
) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if child.exited() {
            return Err("plugin child exited before readiness".into());
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("plugin health check timed out".into());
        }
        if endpoint.healthy(limits, (remaining.as_millis() as u64).clamp(1, 1_000)) {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(80).min(remaining));
    }
}
