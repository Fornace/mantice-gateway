use crate::*;

impl Database {
    /// Read-only upload identity preview. Full admission still runs exactly
    /// once after recovery and rechecks revocation/quota/model permissions.
    pub(crate) fn upload_token_active(&self, hash: &str, now: u64) -> Result<bool, String> {
        let connection = self.connect()?;
        let mut statement = connection.prepare(
            "SELECT 1 FROM tokens WHERE token_hash=? AND deleted_at=0 AND enabled=1 AND (expires_at=0 OR expires_at>?)"
        )?;
        statement.bind_text(1, hash)?;
        statement.bind_i64(2, now as i64)?;
        Ok(statement.step()? == SQLITE_ROW)
    }

    pub(crate) fn load_tokens(&self) -> Result<HashMap<String, TokenQuota>, String> {
        self.load_token_rows(true)
    }

    fn load_token_rows(&self, active_only: bool) -> Result<HashMap<String, TokenQuota>, String> {
        let connection = self.connect()?;
        let suffix = if active_only {
            " WHERE deleted_at=0"
        } else {
            ""
        };
        let mut statement = connection.prepare(&format!(
            "SELECT token_hash,user_id,label,allowed_models,request_limit,token_limit,requests_used,tokens_used,window_start,window_seconds,max_budget_usd,spend_usd,budget_window_seconds,budget_reset_at,expires_at,enabled FROM tokens{suffix}"
        ))?;
        let mut tokens = HashMap::new();
        while statement.step()? == SQLITE_ROW {
            tokens.insert(statement.text(0), token_quota(&statement)?);
        }
        Ok(tokens)
    }
    #[allow(dead_code)]
    pub(crate) fn create_user(&self, id: &str, name: &str, plan: &str) -> Result<(), String> {
        self.create_user_with_group(id, name, plan, None)
    }
    pub(crate) fn create_user_with_group(
        &self,
        id: &str,
        name: &str,
        plan: &str,
        group_id: Option<&str>,
    ) -> Result<(), String> {
        let connection = self.connect()?;
        let mut statement = connection
            .prepare("INSERT INTO users(id,name,plan,group_id,created_at) VALUES(?,?,?,?,?)")?;
        statement.bind_text(1, id)?;
        statement.bind_text(2, name)?;
        statement.bind_text(3, plan)?;
        statement.bind_text(4, group_id.unwrap_or(""))?;
        statement.bind_i64(5, unix_seconds() as i64)?;
        statement.done()
    }
    pub(crate) fn get_user_fields(
        &self,
        id: &str,
    ) -> Result<Option<(String, String, Option<String>)>, String> {
        let connection = self.connect()?;
        let mut statement = connection
            .prepare("SELECT name,plan,group_id FROM users WHERE id=? AND deleted_at=0")?;
        statement.bind_text(1, id)?;
        if statement.step()? != SQLITE_ROW {
            return Ok(None);
        }
        let group_id = match statement.text(2) {
            value if value.is_empty() => None,
            value => Some(value),
        };
        Ok(Some((statement.text(0), statement.text(1), group_id)))
    }

    pub(crate) fn update_user(
        &self,
        id: &str,
        name: &str,
        plan: &str,
        group_id: Option<&str>,
    ) -> Result<bool, String> {
        let connection = self.connect()?;
        let mut statement = connection
            .prepare("UPDATE users SET name=?,plan=?,group_id=? WHERE id=? AND deleted_at=0")?;
        statement.bind_text(1, name)?;
        statement.bind_text(2, plan)?;
        statement.bind_text(3, group_id.unwrap_or(""))?;
        statement.bind_text(4, id)?;
        statement.done()?;
        let mut verify = connection.prepare("SELECT 1 FROM users WHERE id=? AND deleted_at=0")?;
        verify.bind_text(1, id)?;
        Ok(verify.step()? == SQLITE_ROW)
    }
    pub(crate) fn delete_user(&self, id: &str) -> Result<Vec<String>, String> {
        let connection = self.connect()?;
        connection.exec("BEGIN IMMEDIATE")?;
        let result = (|| {
            let mut hashes = Vec::new();
            let mut tokens = connection
                .prepare("SELECT token_hash FROM tokens WHERE user_id=? AND deleted_at=0")?;
            tokens.bind_text(1, id)?;
            while tokens.step()? == SQLITE_ROW {
                hashes.push(tokens.text(0));
            }
            let deleted_at = unix_seconds() as i64;
            let mut retire_tokens = connection.prepare(
                "UPDATE tokens SET enabled=0,deleted_at=? WHERE user_id=? AND deleted_at=0",
            )?;
            retire_tokens.bind_i64(1, deleted_at)?;
            retire_tokens.bind_text(2, id)?;
            retire_tokens.done()?;
            let mut retire_user =
                connection.prepare("UPDATE users SET deleted_at=? WHERE id=? AND deleted_at=0")?;
            retire_user.bind_i64(1, deleted_at)?;
            retire_user.bind_text(2, id)?;
            retire_user.done()?;
            let mut verify =
                connection.prepare("SELECT 1 FROM users WHERE id=? AND deleted_at=0")?;
            verify.bind_text(1, id)?;
            if verify.step()? == SQLITE_ROW {
                return Err("user delete did not persist".to_string());
            }
            Ok(hashes)
        })();
        match result {
            Ok(hashes) => {
                connection.exec("COMMIT")?;
                Ok(hashes)
            }
            Err(error) => {
                let _ = connection.exec("ROLLBACK");
                Err(error)
            }
        }
    }
    pub(crate) fn delete_token(&self, hash: &str) -> Result<bool, String> {
        let connection = self.connect()?;
        connection.exec("BEGIN IMMEDIATE")?;
        let result = (|| {
            let mut exists =
                connection.prepare("SELECT 1 FROM tokens WHERE token_hash=? AND deleted_at=0")?;
            exists.bind_text(1, hash)?;
            if exists.step()? != SQLITE_ROW {
                return Ok(false);
            }
            let mut token = connection.prepare(
                "UPDATE tokens SET enabled=0,deleted_at=? WHERE token_hash=? AND deleted_at=0",
            )?;
            token.bind_i64(1, unix_seconds() as i64)?;
            token.bind_text(2, hash)?;
            token.done()?;
            Ok(true)
        })();
        match result {
            Ok(deleted) => {
                connection.exec("COMMIT")?;
                Ok(deleted)
            }
            Err(error) => {
                let _ = connection.exec("ROLLBACK");
                Err(error)
            }
        }
    }
}

fn token_quota(statement: &DbStatement) -> Result<TokenQuota, String> {
    Ok(TokenQuota {
        user_id: statement.text(1),
        label: statement.text(2),
        allowed_models: parse_allowed_models(&statement.text(3))?,
        request_limit: statement.integer(4).max(0) as u64,
        token_limit: statement.integer(5).max(0) as u64,
        requests_used: statement.integer(6).max(0) as u64,
        tokens_used: statement.integer(7).max(0) as u64,
        window_start: statement.integer(8).max(0) as u64,
        window_seconds: statement.integer(9).max(1) as u64,
        max_budget_usd: statement.double(10).max(0.0),
        spend_usd: statement.double(11).max(0.0),
        budget_window_seconds: statement.integer(12).max(0) as u64,
        budget_reset_at: statement.integer(13).max(0) as u64,
        expires_at: statement.integer(14).max(0) as u64,
        enabled: statement.integer(15) != 0,
    })
}
