use super::*;
use crate::auth::{GoogleAccount, OAuthClientConfig};

impl TaskRepository {
    pub fn oauth_client_config(&self) -> Result<OAuthClientConfig, AppError> {
        let saved: Option<String> = self
            .connection
            .query_row(
                "SELECT value FROM settings WHERE key='google_oauth_client'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        match saved {
            Some(json) => serde_json::from_str(&json)
                .map_err(|e| AppError::new("oauth_config", e.to_string())),
            None => Ok(OAuthClientConfig::default()),
        }
    }

    pub fn save_oauth_client_config(
        &mut self,
        config: OAuthClientConfig,
    ) -> Result<OAuthClientConfig, AppError> {
        let config = config.validate()?;
        let json = serde_json::to_string(&config)
            .map_err(|e| AppError::new("serialization", e.to_string()))?;
        self.connection.execute(
            "INSERT INTO settings(key,value) VALUES('google_oauth_client',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [json],
        )?;
        Ok(config)
    }

    fn read_account(row: &rusqlite::Row<'_>) -> rusqlite::Result<GoogleAccount> {
        let scopes_raw: String = row.get(5)?;
        let granted_scopes = scopes_raw
            .split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        Ok(GoogleAccount {
            account_id: row.get(0)?,
            google_sub: row.get(1)?,
            email: row.get(2)?,
            display_name: row.get(3)?,
            credential_ref: row.get(4)?,
            granted_scopes,
            status: row.get(6)?,
            created_at: row.get(7)?,
            updated_at: row.get(8)?,
        })
    }

    pub fn list_accounts(&self) -> Result<Vec<GoogleAccount>, AppError> {
        let mut statement = self.connection.prepare(
            "SELECT account_id,google_sub,email,display_name,credential_ref,granted_scopes,status,created_at,updated_at FROM accounts ORDER BY updated_at DESC",
        )?;
        let rows = statement.query_map([], Self::read_account)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn account_by_id(&self, account_id: &str) -> Result<GoogleAccount, AppError> {
        self.connection
            .query_row(
                "SELECT account_id,google_sub,email,display_name,credential_ref,granted_scopes,status,created_at,updated_at FROM accounts WHERE account_id=?1",
                [account_id],
                Self::read_account,
            )
            .optional()?
            .ok_or_else(|| AppError::new("not_found", "Google 账号记录不存在"))
    }

    pub fn upsert_account(
        &mut self,
        google_sub: &str,
        email: Option<&str>,
        display_name: Option<&str>,
        granted_scopes: &str,
    ) -> Result<GoogleAccount, AppError> {
        if google_sub.trim().is_empty() {
            return Err(AppError::new("validation", "Google 账号主体标识无效"));
        }
        let now = chrono::Utc::now().to_rfc3339();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing: Option<(String, String)> = tx
            .query_row(
                "SELECT account_id,credential_ref FROM accounts WHERE google_sub=?1",
                [google_sub],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let account_id = if let Some((id, _)) = existing {
            tx.execute(
                "UPDATE accounts SET email=COALESCE(?1,email),display_name=COALESCE(?2,display_name),granted_scopes=?3,status='connected',updated_at=?4 WHERE account_id=?5",
                params![email, display_name, granted_scopes.trim(), now, id],
            )?;
            id
        } else {
            let id = Uuid::new_v4().to_string();
            let credential_ref = format!("google:{id}");
            tx.execute(
                "INSERT INTO accounts(account_id,google_sub,email,display_name,credential_ref,granted_scopes,status,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,'connected',?7,?7)",
                params![id, google_sub, email, display_name, credential_ref, granted_scopes.trim(), now],
            )?;
            id
        };
        let account = tx.query_row(
            "SELECT account_id,google_sub,email,display_name,credential_ref,granted_scopes,status,created_at,updated_at FROM accounts WHERE account_id=?1",
            [&account_id],
            Self::read_account,
        )?;
        tx.commit()?;
        Ok(account)
    }

    pub fn set_account_status(
        &mut self,
        account_id: &str,
        status: &str,
    ) -> Result<GoogleAccount, AppError> {
        if !matches!(status, "connected" | "reauth_required" | "signed_out") {
            return Err(AppError::new("validation", "账号状态无效"));
        }
        let now = chrono::Utc::now().to_rfc3339();
        let changed = self.connection.execute(
            "UPDATE accounts SET status=?1,updated_at=?2 WHERE account_id=?3",
            params![status, now, account_id],
        )?;
        if changed == 0 {
            return Err(AppError::new("not_found", "Google 账号记录不存在"));
        }
        self.account_by_id(account_id)
    }
}

#[cfg(test)]
mod tests;
