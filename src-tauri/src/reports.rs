use crate::tasks::AppError;
use chrono::{NaiveDate, TimeZone};
use serde::{Deserialize, Serialize};

fn default_theme() -> String {
    "system".into()
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopSettings {
    pub time_zone: String,
    pub focus_ms: i64,
    pub short_break_ms: i64,
    pub long_break_ms: i64,
    pub notifications_enabled: bool,
    pub close_to_tray: bool,
    #[serde(default = "default_theme")]
    pub theme: String,
}

impl Default for DesktopSettings {
    fn default() -> Self {
        Self {
            time_zone: "Asia/Shanghai".into(),
            focus_ms: 1500000,
            short_break_ms: 300000,
            long_break_ms: 900000,
            notifications_enabled: true,
            close_to_tray: true,
            theme: default_theme(),
        }
    }
}

impl DesktopSettings {
    pub fn validate(&self) -> Result<(), AppError> {
        if self.time_zone.parse::<chrono_tz::Tz>().is_err() {
            return Err(AppError::new("validation", "显示时区无效"));
        }
        if [self.focus_ms, self.short_break_ms, self.long_break_ms]
            .iter()
            .any(|v| !(1..=86400000).contains(v))
        {
            return Err(AppError::new(
                "validation",
                "周期时长需大于 0 且不超过 24 小时",
            ));
        }
        if !matches!(self.theme.as_str(), "light" | "dark" | "system") {
            return Err(AppError::new("validation", "外观主题设置无效"));
        }
        Ok(())
    }
}

pub fn day_range(date: &str, time_zone: &str) -> Result<(i64, i64), AppError> {
    let day = NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .map_err(|_| AppError::new("validation", "日期格式无效"))?;
    let zone: chrono_tz::Tz = time_zone
        .parse()
        .map_err(|_| AppError::new("validation", "显示时区无效"))?;
    let next = day
        .succ_opt()
        .ok_or_else(|| AppError::new("validation", "日期超出范围"))?;
    let boundary = |d: NaiveDate| {
        zone.from_local_datetime(&d.and_hms_opt(0, 0, 0).expect("midnight"))
            .earliest()
            .map(|v| v.timestamp_millis())
            .ok_or_else(|| AppError::new("validation", "该时区的日期边界不存在，请选择其他日期"))
    };
    Ok((boundary(day)?, boundary(next)?))
}

pub fn slice_duration(start: i64, end: i64, active: i64, from: i64, to: i64) -> i64 {
    if active <= 0 || to <= from {
        return 0;
    }
    let end = if end > start {
        end
    } else {
        start.saturating_add(active)
    };
    let left = from.max(start);
    let right = to.min(end);
    if right <= left {
        return 0;
    }
    let span = i128::from(end) - i128::from(start);
    let cumulative = |at: i64| i128::from(active) * (i128::from(at) - i128::from(start)) / span;
    (cumulative(right) - cumulative(left)) as i64
}

#[derive(Debug, Clone, Serialize)]
pub struct HistorySegment {
    pub segment_id: String,
    pub ordinal: i64,
    pub started_at: i64,
    pub ended_at: i64,
    pub active_ms: i64,
    pub valid: bool,
    pub recovery_reason: Option<String>,
}

#[derive(Serialize)]
pub struct HistorySession {
    pub description: String,
    pub expected_outcome: String,
    pub session_id: String,
    pub task_id: String,
    pub title: String,
    pub state: String,
    pub end_reason: Option<String>,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub target_ms: i64,
    pub confirmed_active_ms: i64,
    pub day_active_ms: i64,
    pub segments: Vec<HistorySegment>,
}

#[derive(Serialize)]
pub struct DayReport {
    pub date: String,
    pub time_zone: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub total_active_ms: i64,
    pub task_totals: std::collections::BTreeMap<String, i64>,
    pub sessions: Vec<HistorySession>,
    pub cumulative_task_totals: std::collections::BTreeMap<String, i64>,
}

#[derive(Serialize)]
pub struct HistoryEvent {
    pub event_id: String,
    pub event_type: String,
    pub task_id: Option<String>,
    pub session_id: Option<String>,
    pub occurred_at: String,
    pub recorded_at: String,
    pub origin: String,
    pub actor: String,
    pub payload: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionNote {
    pub note_id: String,
    pub task_id: String,
    pub session_id: Option<String>,
    pub version: i64,
    pub category: String,
    pub content: String,
    pub rating: Option<i64>,
    pub created_at: String,
    pub supersedes_id: Option<String>,
    pub is_active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoteInput {
    pub task_id: String,
    pub session_id: Option<String>,
    pub category: String,
    pub content: String,
    pub rating: Option<i64>,
    pub supersedes_id: Option<String>,
}

impl NoteInput {
    pub fn validate(mut self) -> Result<Self, AppError> {
        if !matches!(
            self.category.as_str(),
            "outcome" | "unfinished_reason" | "rating" | "pause_reason" | "reflection"
        ) {
            return Err(AppError::new("validation", "笔记类别无效"));
        }
        if let Some(rating) = self.rating {
            if !(1..=5).contains(&rating) {
                return Err(AppError::new("validation", "主观专注评分需为 1–5 分"));
            }
        }
        self.content = self.content.trim().to_owned();
        if self.category == "rating" {
            let rating = self
                .rating
                .ok_or_else(|| AppError::new("validation", "请选择 1–5 分主观专注评分"))?;
            if self.content.is_empty() {
                self.content = format!("主观专注评分 {rating}/5");
            }
        }
        if self.content.is_empty() || self.content.chars().count() > 4000 {
            return Err(AppError::new("validation", "笔记内容需为 1–4000 个字符"));
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn midnight_slices_preserve_total_even_with_fractional_distribution() {
        assert_eq!(
            slice_duration(0, 3, 5, 0, 1) + slice_duration(0, 3, 5, 1, 3),
            5
        );
        assert_eq!(slice_duration(100, 200, 100, 0, 150), 50);
        assert_eq!(slice_duration(100, 200, 100, 150, 300), 50);
        assert_eq!(slice_duration(0, 100, 0, 0, 100), 0);
    }
    #[test]
    fn daylight_saving_days_have_real_lengths() {
        let (a, b) = day_range("2026-03-08", "America/New_York").unwrap();
        assert_eq!(b - a, 23 * 3600000);
        let (a, b) = day_range("2026-11-01", "America/New_York").unwrap();
        assert_eq!(b - a, 25 * 3600000);
        assert!(day_range("bad", "UTC").is_err());
        assert!(day_range("2026-12-02", "Bad/Zone").is_err());
    }
}
