use crate::*;

/// The 16 bytes every SQLite database file begins with.
const SQLITE_FILE_HEADER: &[u8; 16] = b"SQLite format 3\0";

pub(crate) fn repository_format_check() -> Result<(), String> {
    for path in ["Cargo.toml", "src/main.rs"] {
        let content = fs::read_to_string(path).map_err(|error| format!("{path}: {error}"))?;
        if !content.ends_with('\n') {
            return Err(format!("{path} must end with a newline"));
        }
        for (index, line) in content.lines().enumerate() {
            if line.ends_with(' ') || line.ends_with('\t') {
                return Err(format!("{path}:{} has trailing whitespace", index + 1));
            }
        }
    }
    Ok(())
}

pub(crate) fn load_required_routing(
    database: &Database,
    allow_fresh_install: bool,
) -> Result<RoutingRegistry, String> {
    let routing = database.load_routing()?;
    if allow_fresh_install {
        validate_routing_registry(&routing)?;
    } else {
        if routing.providers.is_empty()
            || routing.deployments.is_empty()
            || routing.model_groups.is_empty()
        {
            return Err(
                "routing database is empty or incomplete; restore a verified SQLite backup"
                    .to_string(),
            );
        }
        validate_routing_registry_non_empty(&routing)?;
    }
    Ok(routing)
}

/// Resolve `DATABASE_PATH` to one specific SQLite file.
///
/// By default the file must already exist and start with the SQLite header so a
/// production unit can never silently adopt an empty decoy file. When
/// `MANTICE_ALLOW_FRESH_INSTALL=1` is set (default in Docker for fresh
/// self-hosted installations), a missing file at an absolute path is created
/// cleanly on first boot while existing non-SQLite/0-byte files remain rejected.
pub(crate) fn verified_database_path(allow_fresh_install: bool) -> Result<String, String> {
    let path = match env::var("DATABASE_PATH") {
        Ok(value) if !value.trim().is_empty() => value,
        _ if allow_fresh_install => "/data/gateway.db".to_string(),
        _ => return Err("DATABASE_PATH must name an existing SQLite database".to_string()),
    };
    prepare_database_path(&path, allow_fresh_install)?;
    Ok(path)
}

fn prepare_database_path(path: &str, allow_fresh_install: bool) -> Result<(), String> {
    let file = std::path::Path::new(path);
    if !file.is_absolute() {
        return Err(format!(
            "DATABASE_PATH {path} must be absolute; a relative path resolves against              the working directory and can open the wrong database"
        ));
    }
    if file.exists() || !allow_fresh_install {
        return verify_database_file(path);
    }
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            format!(
                "create DATABASE_PATH directory {}: {error}",
                parent.display()
            )
        })?;
    }
    Ok(())
}

fn verify_database_file(path: &str) -> Result<(), String> {
    if !std::path::Path::new(path).is_absolute() {
        return Err(format!(
            "DATABASE_PATH {path} must be absolute; a relative path resolves against \
             the working directory and can open the wrong database"
        ));
    }
    let metadata =
        fs::metadata(path).map_err(|error| format!("inspect DATABASE_PATH {path}: {error}"))?;
    if !metadata.is_file() {
        return Err(format!("DATABASE_PATH {path} is not a regular file"));
    }
    let mut header = [0u8; 16];
    let mut file =
        fs::File::open(path).map_err(|error| format!("open DATABASE_PATH {path}: {error}"))?;
    if file.read_exact(&mut header).is_err() || &header != SQLITE_FILE_HEADER {
        return Err(format!(
            "DATABASE_PATH {path} holds {} bytes and does not begin with the SQLite \
             file header; point it at the verified database or restore a backup",
            metadata.len()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(String);

    impl Drop for Scratch {
        fn drop(&mut self) {
            for suffix in ["", "-wal", "-shm"] {
                let _ = fs::remove_file(format!("{}{suffix}", self.0));
            }
        }
    }

    fn scratch(label: &str) -> Scratch {
        Scratch(format!("/tmp/mantice-{label}-{}.db", random_secret()))
    }

    #[test]
    fn relative_path_is_refused_even_when_it_names_a_real_database() {
        let file = scratch("relative");
        Database::new(file.0.clone()).unwrap();
        let relative = file.0.trim_start_matches('/');
        let error = verify_database_file(relative).unwrap_err();
        assert!(error.contains("must be absolute"), "{error}");
    }

    #[test]
    fn empty_file_is_refused_before_the_schema_can_be_written_into_it() {
        let file = scratch("empty");
        fs::write(&file.0, b"").unwrap();
        let error = verify_database_file(&file.0).unwrap_err();
        assert!(error.contains("holds 0 bytes"), "{error}");
        assert_eq!(fs::metadata(&file.0).unwrap().len(), 0);
    }

    #[test]
    fn a_populated_database_is_accepted() {
        let file = scratch("populated");
        Database::new(file.0.clone()).unwrap();
        verify_database_file(&file.0).unwrap();
    }

    #[test]
    fn a_missing_path_reports_the_path_it_inspected() {
        let error = verify_database_file("/tmp/mantice-absent-database.db").unwrap_err();
        assert!(error.contains("/tmp/mantice-absent-database.db"), "{error}");
    }
}
