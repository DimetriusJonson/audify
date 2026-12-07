//! Generation context (plan §7.1): time of day, activity override, limits,
//! and the deterministic seed.

use chrono::{DateTime, Datelike, Local, NaiveDate, Timelike};

/// Local-time buckets (plan §7.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TimeBucket {
    Night,
    Morning,
    Day,
    Evening,
}

impl TimeBucket {
    pub fn from_hour(hour: u8) -> Self {
        match hour {
            5..=10 => TimeBucket::Morning,
            11..=16 => TimeBucket::Day,
            17..=21 => TimeBucket::Evening,
            _ => TimeBucket::Night, // 22:00–04:59
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            TimeBucket::Night => "night",
            TimeBucket::Morning => "morning",
            TimeBucket::Day => "day",
            TimeBucket::Evening => "evening",
        }
    }
}

/// Everything a generation run depends on. Built once per request; tests pass
/// `at` explicitly.
pub struct SmartContext {
    pub key: String,
    pub activity: Option<String>,
    pub at: DateTime<Local>,
    pub time_bucket: TimeBucket,
    /// 0 = Monday … 6 = Sunday.
    pub weekday: u8,
    pub is_weekend: bool,
    pub limit: usize,
    pub seed: u64,
}

impl SmartContext {
    pub fn new(
        key: impl Into<String>,
        activity: Option<String>,
        at: DateTime<Local>,
        limit: usize,
        seed: u64,
    ) -> Self {
        let hour = at.hour() as u8;
        let weekday = at.weekday().num_days_from_monday();
        Self {
            key: key.into(),
            activity,
            time_bucket: TimeBucket::from_hour(hour),
            is_weekend: weekday >= 5,
            weekday: weekday as u8,
            at,
            limit: limit.clamp(20, 200),
            seed,
        }
    }

    /// Default seed: `YYYY-MM-DD + key` — the playlist stays stable during
    /// the day; «Обновить» passes a timestamp seed instead (plan §7.6).
    pub fn default_seed(key: &str, date: NaiveDate) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        date.to_string().hash(&mut hasher);
        key.hash(&mut hasher);
        hasher.finish()
    }

    /// RFC3339 with offset, for `generated_at` / history.
    pub fn now_rfc3339(&self) -> String {
        self.at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    }
}
