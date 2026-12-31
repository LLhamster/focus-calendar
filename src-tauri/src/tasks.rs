use chrono::{DateTime, NaiveDate, SecondsFormat};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize)]
pub struct AppError {
    pub code: &'static str,
    pub message: String,
}

impl AppError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl From<rusqlite::Error> for AppError {
    fn from(error: rusqlite::Error) -> Self {
        Self::new("database", format!("数据库操作失败：{error}"))
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for AppError {}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskInput {
    pub title: String,
    pub target_ms: i64,
    #[serde(default)]
    pub description: String,
    pub expected_outcome: String,
    pub time_zone: String,
    pub planned_start_utc: Option<String>,
    pub planned_end_utc: Option<String>,
    pub all_day_start_date: Option<String>,
    pub all_day_end_date: Option<String>,
}

impl TaskInput {
    pub fn validate(mut self) -> Result<Self, AppError> {
        self.title = self.title.trim().to_owned();
        self.description = self.description.trim().to_owned();
        if self.description.chars().count() > 4000 {
            return Err(AppError::new("validation", "任务描述不能超过 4000 个字符"));
        }
        self.expected_outcome = self.expected_outcome.trim().to_owned();
        if self.title.is_empty() || self.title.chars().count() > 200 {
            return Err(AppError::new("validation", "任务名称需为 1–200 个字符"));
        }
        if !(1..=86_400_000).contains(&self.target_ms) {
            return Err(AppError::new(
                "validation",
                "专注目标需大于 0，且不超过 24 小时",
            ));
        }
        if self.expected_outcome.chars().count() > 4000 {
            return Err(AppError::new("validation", "预期成果不能超过 4000 个字符"));
        }
        if self.time_zone.parse::<chrono_tz::Tz>().is_err() {
            return Err(AppError::new("validation", "请选择有效的 IANA 时区"));
        }
        match (&self.planned_start_utc, &self.planned_end_utc) {
            (Some(start), Some(end)) => {
                let start = DateTime::parse_from_rfc3339(start)
                    .map_err(|_| AppError::new("validation", "计划开始时间格式无效"))?;
                let end = DateTime::parse_from_rfc3339(end)
                    .map_err(|_| AppError::new("validation", "计划结束时间格式无效"))?;
                if end <= start {
                    return Err(AppError::new("validation", "计划结束必须晚于开始"));
                }
                self.planned_start_utc =
                    Some(start.to_utc().to_rfc3339_opts(SecondsFormat::Millis, true));
                self.planned_end_utc =
                    Some(end.to_utc().to_rfc3339_opts(SecondsFormat::Millis, true));
            }
            (None, None) => {}
            _ => return Err(AppError::new("validation", "计划开始与结束需同时填写")),
        }
        match (&self.all_day_start_date, &self.all_day_end_date) {
            (Some(start), Some(end)) => {
                let start = NaiveDate::parse_from_str(start, "%Y-%m-%d")
                    .map_err(|_| AppError::new("validation", "全天开始日期无效"))?;
                let end = NaiveDate::parse_from_str(end, "%Y-%m-%d")
                    .map_err(|_| AppError::new("validation", "全天结束日期无效"))?;
                if end <= start || self.planned_start_utc.is_some() {
                    return Err(AppError::new(
                        "validation",
                        "全天结束为排他上界，且不能同时设置定时计划",
                    ));
                }
                self.all_day_start_date = Some(start.to_string());
                self.all_day_end_date = Some(end.to_string());
            }
            (None, None) => {}
            _ => return Err(AppError::new("validation", "全天开始与结束需同时填写")),
        }
        Ok(self)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub task_id: String,
    pub title: String,
    pub status: String,
    pub target_ms: i64,
    #[serde(default)]
    pub description: String,
    pub expected_outcome: String,
    pub time_zone: String,
    pub planned_start_utc: Option<String>,
    pub planned_end_utc: Option<String>,
    pub all_day_start_date: Option<String>,
    pub all_day_end_date: Option<String>,
    pub local_revision: i64,
    pub deleted_at: Option<i64>,
    #[serde(default = "default_source_kind")]
    pub source_kind: String,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub managed: bool,
}

fn default_source_kind() -> String {
    "local".into()
}
