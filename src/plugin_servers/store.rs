use super::*;

pub(super) fn init(db: &Database) -> Result<(), String> {
    db.exec(
        "CREATE TABLE IF NOT EXISTS plugin_repositories (
            id TEXT PRIMARY KEY, url TEXT NOT NULL UNIQUE, name TEXT NOT NULL,
            description TEXT NOT NULL DEFAULT '', homepage TEXT NOT NULL DEFAULT '',
            manifest_json TEXT NOT NULL, fetched_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS installed_plugins (
            id TEXT PRIMARY KEY, repo_url TEXT NOT NULL DEFAULT '', name TEXT NOT NULL,
            version TEXT NOT NULL DEFAULT '', mode TEXT NOT NULL, endpoint_url TEXT NOT NULL DEFAULT '',
            auth_token TEXT NOT NULL DEFAULT '', binary_path TEXT NOT NULL DEFAULT '',
            binary_sha256 TEXT NOT NULL DEFAULT '', oci_image TEXT NOT NULL DEFAULT '',
            manifest_json TEXT NOT NULL, enabled INTEGER NOT NULL DEFAULT 1,
            status TEXT NOT NULL DEFAULT 'stopped', last_error TEXT NOT NULL DEFAULT '',
            installed_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
        );",
    )
}

pub(super) fn repositories(db: &Database) -> Result<Vec<repo::Repository>, String> {
    let conn = db.connect()?;
    let mut query =
        conn.prepare("SELECT url,manifest_json,fetched_at FROM plugin_repositories ORDER BY id")?;
    let mut rows = Vec::new();
    while query.step()? == SQLITE_ROW {
        rows.push(repo::Repository {
            url: query.text(0),
            manifest: Json::parse(query.text(1).as_bytes())?,
            fetched_at: query.integer(2) as u64,
        });
    }
    Ok(rows)
}

pub(super) fn save_repo(db: &Database, repo: &repo::Repository) -> Result<(), String> {
    let conn = db.connect()?;
    let mut query = conn.prepare(
        "INSERT INTO plugin_repositories (id,url,name,description,homepage,manifest_json,fetched_at)
         VALUES (?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET name=excluded.name,
         description=excluded.description,homepage=excluded.homepage,
         manifest_json=excluded.manifest_json,fetched_at=excluded.fetched_at WHERE url=excluded.url",
    )?;
    let m = &repo.manifest;
    for (index, value) in [
        text(m, "id"),
        &repo.url,
        text(m, "name"),
        text(m, "description"),
        text(m, "homepage"),
        &m.encode(),
    ]
    .into_iter()
    .enumerate()
    {
        query.bind_text(index as i32 + 1, value)?;
    }
    query.bind_i64(7, repo.fetched_at as i64)?;
    query.done()?;
    let mut check = conn.prepare("SELECT 1 FROM plugin_repositories WHERE id=? AND url=?")?;
    check.bind_text(1, text(m, "id"))?;
    check.bind_text(2, &repo.url)?;
    if check.step()? != SQLITE_ROW {
        return Err("repository ID belongs to another URL".into());
    }
    Ok(())
}

#[derive(Clone, Default)]
pub(super) struct Installed {
    pub id: String,
    pub repo_url: String,
    pub mode: String,
    pub endpoint_url: String,
    pub auth_token: String,
    pub binary_path: String,
    pub binary_sha256: String,
    pub oci_image: String,
    pub manifest: Json,
    pub enabled: bool,
    pub status: String,
    pub last_error: String,
    pub installed_at: u64,
    pub updated_at: u64,
}

impl Installed {
    pub fn json(&self) -> Json {
        object([
            ("id", Json::string(&self.id)),
            ("name", Json::string(text(&self.manifest, "name"))),
            ("version", Json::string(text(&self.manifest, "version"))),
            ("repoUrl", Json::string(&self.repo_url)),
            ("mode", Json::string(&self.mode)),
            ("endpointUrl", Json::string(&self.endpoint_url)),
            ("ociImage", Json::string(&self.oci_image)),
            ("enabled", Json::Bool(self.enabled)),
            ("status", Json::string(&self.status)),
            ("lastError", Json::string(&self.last_error)),
            ("installedAt", Json::number(self.installed_at)),
            ("updatedAt", Json::number(self.updated_at)),
        ])
    }
}

pub(super) fn installed(db: &Database) -> Result<Vec<Installed>, String> {
    let conn = db.connect()?;
    let mut q = conn.prepare("SELECT id,repo_url,mode,endpoint_url,auth_token,binary_path,binary_sha256,
        oci_image,manifest_json,enabled,status,last_error,installed_at,updated_at FROM installed_plugins ORDER BY id")?;
    let mut rows = Vec::new();
    while q.step()? == SQLITE_ROW {
        rows.push(Installed {
            id: q.text(0),
            repo_url: q.text(1),
            mode: q.text(2),
            endpoint_url: q.text(3),
            auth_token: q.text(4),
            binary_path: q.text(5),
            binary_sha256: q.text(6),
            oci_image: q.text(7),
            manifest: Json::parse(q.text(8).as_bytes())?,
            enabled: q.integer(9) != 0,
            status: q.text(10),
            last_error: q.text(11),
            installed_at: q.integer(12) as u64,
            updated_at: q.integer(13) as u64,
        });
    }
    Ok(rows)
}

pub(super) fn save_plugin(db: &Database, row: &Installed) -> Result<(), String> {
    let conn = db.connect()?;
    let mut q = conn.prepare(
        "INSERT INTO installed_plugins (id,repo_url,name,version,mode,endpoint_url,auth_token,
            binary_path,binary_sha256,oci_image,manifest_json,status,last_error,enabled,installed_at,updated_at)
         VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET
            name=excluded.name,version=excluded.version,manifest_json=excluded.manifest_json,
            enabled=excluded.enabled,status=excluded.status,last_error=excluded.last_error,updated_at=excluded.updated_at",
    )?;
    for (i, value) in [
        row.id.as_str(),
        &row.repo_url,
        text(&row.manifest, "name"),
        text(&row.manifest, "version"),
        &row.mode,
        &row.endpoint_url,
        &row.auth_token,
        &row.binary_path,
        &row.binary_sha256,
        &row.oci_image,
        &row.manifest.encode(),
        &row.status,
        &row.last_error,
    ]
    .into_iter()
    .enumerate()
    {
        q.bind_text(i as i32 + 1, value)?;
    }
    q.bind_i64(14, i64::from(row.enabled))?;
    q.bind_i64(15, row.installed_at as i64)?;
    q.bind_i64(16, row.updated_at as i64)?;
    q.done()
}

pub(super) fn delete_repo(db: &Database, id: &str) -> Result<(), String> {
    let conn = db.connect()?;
    let mut q = conn.prepare("DELETE FROM plugin_repositories WHERE id=?")?;
    q.bind_text(1, id)?;
    q.done()
}

pub(super) fn uninstall(
    db: &Database,
    id: &str,
    quarantined: &[&ProviderConfig],
) -> Result<(), String> {
    let conn = db.connect()?;
    conn.exec("BEGIN IMMEDIATE")?;
    let mut delete = conn.prepare("DELETE FROM installed_plugins WHERE id=?")?;
    delete.bind_text(1, id)?;
    delete.done()?;
    for provider in quarantined {
        let mut update = conn.prepare("UPDATE routing_provider_accounts SET json=? WHERE id=?")?;
        update.bind_text(1, &provider_to_json(provider).encode())?;
        update.bind_text(2, &provider.id)?;
        update.done()?;
    }
    conn.exec("COMMIT")
}
