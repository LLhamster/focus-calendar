use super::*;
use crate::export::sha256_hex;
use serde::Serialize;
use std::fs;
use std::path::Path;
use std::time::Instant;

#[derive(Debug, Clone, Serialize)]
pub struct BackupResult {
    pub file_path: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub schema_version: i64,
    pub integrity_ok: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct BackupVerifyResult {
    pub file_path: String,
    pub schema_version: i64,
    pub integrity_ok: bool,
    pub tasks_count: i64,
    pub sessions_count: i64,
    pub events_count: i64,
    pub notes_count: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RestoreResult {
    pub safety_backup_path: String,
    pub restored_from: String,
    pub schema_version: i64,
    pub tasks_count: i64,
    pub sessions_count: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct HealthReport {
    pub schema_version: i64,
    pub integrity_check: String,
    pub journal_mode: String,
    pub synchronous_mode: i64,
    pub tasks_count: i64,
    pub sessions_count: i64,
    pub segments_count: i64,
    pub events_count: i64,
    pub notes_count: i64,
    pub analysis_runs_count: i64,
    pub query_elapsed_ms: u64,
}

impl TaskRepository {
    pub fn backup_database(&self, output_dir: &str) -> Result<BackupResult, AppError> {
        let dir = Path::new(output_dir.trim());
        if output_dir.trim().is_empty() || !dir.exists() || !dir.is_dir() {
            return Err(AppError::new(
                "invalid_path",
                "备份目录不存在，请选择有效目录",
            ));
        }
        let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
        let short_id: String = Uuid::new_v4()
            .to_string()
            .chars()
            .filter(|c| *c != '-')
            .take(8)
            .collect();
        let file_name = format!("focus-backup-{stamp}-{short_id}.sqlite3");
        let temp_path = dir.join(format!(".{file_name}.tmp"));
        let final_path = dir.join(&file_name);

        let backup_res = self
            .connection
            .backup("main", &temp_path, rusqlite::backup::NO_PROGRESS);
        if let Err(err) = backup_res {
            let _ = fs::remove_file(&temp_path);
            return Err(AppError::new("backup", format!("在线备份失败：{err}")));
        }

        let verified = Self::verify_backup_file(&temp_path.to_string_lossy());
        let verified = match verified {
            Ok(v) if v.integrity_ok => v,
            Ok(_) => {
                let _ = fs::remove_file(&temp_path);
                return Err(AppError::new(
                    "backup",
                    "备份完整性校验未通过，已清理临时文件",
                ));
            }
            Err(err) => {
                let _ = fs::remove_file(&temp_path);
                return Err(err);
            }
        };

        let bytes = fs::read(&temp_path).map_err(|e| {
            let _ = fs::remove_file(&temp_path);
            AppError::new("io", format!("读取备份校验哈希失败：{e}"))
        })?;
        let sha256 = sha256_hex(&bytes);
        let size_bytes = bytes.len() as u64;
        fs::rename(&temp_path, &final_path).map_err(|e| {
            let _ = fs::remove_file(&temp_path);
            AppError::new("io", format!("保存备份文件失败：{e}"))
        })?;

        Ok(BackupResult {
            file_path: final_path.to_string_lossy().into_owned(),
            sha256,
            size_bytes,
            schema_version: verified.schema_version,
            integrity_ok: true,
        })
    }

    pub fn verify_backup_file(path: &str) -> Result<BackupVerifyResult, AppError> {
        let p = Path::new(path.trim());
        if path.trim().is_empty() || !p.exists() || !p.is_file() {
            return Err(AppError::new("invalid_path", "备份文件不存在"));
        }
        let conn = Connection::open_with_flags(
            p,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| AppError::new("backup_invalid", format!("无法打开备份文件：{e}")))?;
        let integrity: String = conn
            .pragma_query_value(None, "integrity_check", |r| r.get(0))
            .map_err(|e| AppError::new("backup_invalid", format!("备份已损坏：{e}")))?;
        let schema_version: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(|e| AppError::new("backup_invalid", format!("无法读取版本：{e}")))?;
        if integrity != "ok" {
            return Err(AppError::new(
                "backup_invalid",
                format!("备份完整性检查失败：{integrity}"),
            ));
        }
        if schema_version <= 0 || schema_version > CURRENT_SCHEMA_VERSION {
            return Err(AppError::new(
                "schema_version",
                format!(
                    "备份数据库版本（v{schema_version}）不受当前应用支持（最高 v{CURRENT_SCHEMA_VERSION}）"
                ),
            ));
        }
        let tasks_count: i64 = conn
            .query_row("SELECT count(*) FROM tasks", [], |r| r.get(0))
            .map_err(|e| AppError::new("backup_invalid", format!("缺少核心 tasks 表：{e}")))?;
        let sessions_count: i64 = conn
            .query_row("SELECT count(*) FROM focus_sessions", [], |r| r.get(0))
            .unwrap_or(0);
        let events_count: i64 = conn
            .query_row("SELECT count(*) FROM execution_events", [], |r| r.get(0))
            .unwrap_or(0);
        let notes_count: i64 = conn
            .query_row("SELECT count(*) FROM execution_notes", [], |r| r.get(0))
            .unwrap_or(0);
        Ok(BackupVerifyResult {
            file_path: p.to_string_lossy().into_owned(),
            schema_version,
            integrity_ok: true,
            tasks_count,
            sessions_count,
            events_count,
            notes_count,
        })
    }

    pub fn restore_database(&mut self, backup_path: &str) -> Result<RestoreResult, AppError> {
        let verified = Self::verify_backup_file(backup_path)?;
        // Always take an automatic safety backup of the current DB before restoring.
        let safety_path = self
            .db_path
            .with_file_name(format!("focus-before-restore-{}.sqlite3", Uuid::new_v4()));
        self.connection
            .backup("main", &safety_path, rusqlite::backup::NO_PROGRESS)
            .map_err(|e| AppError::new("backup", format!("恢复前保护原库失败：{e}")))?;

        let source = Connection::open_with_flags(
            backup_path.trim(),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| AppError::new("backup_invalid", format!("无法读取备份：{e}")))?;

        // Copy backup contents into the live database safely via SQLite Backup API.
        {
            let backup = rusqlite::backup::Backup::new(&source, &mut self.connection)
                .map_err(|e| AppError::new("restore", format!("初始化恢复失败：{e}")))?;
            backup
                .run_to_completion(100, Duration::from_millis(5), None)
                .map_err(|e| AppError::new("restore", format!("恢复写入失败：{e}")))?;
        }
        drop(source);

        // Ensure restored older backups (v1..v5) are migrated up to current schema version.
        let restored_ver: i64 = self
            .connection
            .pragma_query_value(None, "user_version", |r| r.get(0))?;
        if restored_ver < CURRENT_SCHEMA_VERSION {
            let migrations: [(i64, &str); 5] = [
                (2, include_str!("../migrations/002_timer.sql")),
                (3, include_str!("../migrations/003_notes.sql")),
                (4, include_str!("../migrations/004_google_sync.sql")),
                (5, include_str!("../migrations/005_cross_device_sync.sql")),
                (6, include_str!("../migrations/006_analysis.sql")),
            ];
            for (target_ver, sql) in migrations {
                let cur: i64 = self
                    .connection
                    .pragma_query_value(None, "user_version", |r| r.get(0))?;
                if cur < target_ver {
                    let tx = self
                        .connection
                        .transaction_with_behavior(TransactionBehavior::Immediate)?;
                    tx.execute_batch(sql)?;
                    tx.execute(
                        "INSERT OR IGNORE INTO schema_migrations(version,applied_at) VALUES(?1,?2)",
                        params![target_ver, chrono::Utc::now().timestamp_millis()],
                    )?;
                    tx.pragma_update(None, "user_version", target_ver)?;
                    tx.commit()?;
                }
            }
        }
        self.connection.pragma_update(None, "foreign_keys", "ON")?;
        self.initialize_timer()?;

        Ok(RestoreResult {
            safety_backup_path: safety_path.to_string_lossy().into_owned(),
            restored_from: verified.file_path,
            schema_version: CURRENT_SCHEMA_VERSION,
            tasks_count: verified.tasks_count,
            sessions_count: verified.sessions_count,
        })
    }

    pub fn diagnostics_health(&self) -> Result<HealthReport, AppError> {
        let start = Instant::now();
        let schema_version: i64 =
            self.connection
                .pragma_query_value(None, "user_version", |r| r.get(0))?;
        let integrity_check: String =
            self.connection
                .pragma_query_value(None, "integrity_check", |r| r.get(0))?;
        let journal_mode: String =
            self.connection
                .pragma_query_value(None, "journal_mode", |r| r.get(0))?;
        let synchronous_mode: i64 =
            self.connection
                .pragma_query_value(None, "synchronous", |r| r.get(0))?;
        let tasks_count: i64 =
            self.connection
                .query_row("SELECT count(*) FROM tasks", [], |r| r.get(0))?;
        let sessions_count: i64 =
            self.connection
                .query_row("SELECT count(*) FROM focus_sessions", [], |r| r.get(0))?;
        let segments_count: i64 =
            self.connection
                .query_row("SELECT count(*) FROM focus_segments", [], |r| r.get(0))?;
        let events_count: i64 =
            self.connection
                .query_row("SELECT count(*) FROM execution_events", [], |r| r.get(0))?;
        let notes_count: i64 =
            self.connection
                .query_row("SELECT count(*) FROM execution_notes", [], |r| r.get(0))?;
        let analysis_runs_count: i64 =
            self.connection
                .query_row("SELECT count(*) FROM analysis_runs", [], |r| r.get(0))?;
        let query_elapsed_ms = start.elapsed().as_millis() as u64;
        Ok(HealthReport {
            schema_version,
            integrity_check,
            journal_mode,
            synchronous_mode,
            tasks_count,
            sessions_count,
            segments_count,
            events_count,
            notes_count,
            analysis_runs_count,
            query_elapsed_ms,
        })
    }
}

#[cfg(test)]
mod tests;
