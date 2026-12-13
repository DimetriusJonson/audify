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
            // Any client-requested length is honoured (CODE_REVIEW №16): the
            // lower bound only protects against a zero-length playlist.
            limit: limit.clamp(1, 200),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn at(hour: u8) -> DateTime<Local> {
        // A fixed date; only the hour matters for the bucket.
        NaiveDate::from_ymd_opt(2025, 3, 15)
            .unwrap()
            .and_hms_opt(u32::from(hour), 0, 0)
            .unwrap()
            .and_local_timezone(Local)
            .single()
            .unwrap()
    }

    /// The bucket boundaries from plan §7.1, including both sides of every
    /// edge (CODE_REVIEW №15 — `repo::history` must agree with these).
    #[test]
    fn time_bucket_boundaries() {
        let cases: &[(u8, TimeBucket)] = &[
            (0, TimeBucket::Night),
            (4, TimeBucket::Night),
            (5, TimeBucket::Morning),
            (10, TimeBucket::Morning),
            (11, TimeBucket::Day),
            (16, TimeBucket::Day),
            (17, TimeBucket::Evening),
            (21, TimeBucket::Evening),
            (22, TimeBucket::Night),
            (23, TimeBucket::Night),
        ];
        for (hour, expected) in cases {
            assert_eq!(TimeBucket::from_hour(*hour), *expected, "hour {hour}");
            assert_eq!(SmartContext::new("k", None, at(*hour), 50, 1).time_bucket, *expected);
        }
        // The stored strings are the plan's vocabulary.
        assert_eq!(TimeBucket::Night.as_str(), "night");
        assert_eq!(TimeBucket::Morning.as_str(), "morning");
        assert_eq!(TimeBucket::Day.as_str(), "day");
        assert_eq!(TimeBucket::Evening.as_str(), "evening");
    }

    /// The context mirrors the bucket of the hour it was built with.
    #[test]
    fn history_bucket_matches_context_bucket() {
        for hour in 0..24 {
            let ctx = SmartContext::new("k", None, at(hour), 50, 1);
            // `repo::history::mark_played` derives its bucket the same way.
            assert_eq!(ctx.time_bucket.as_str(), TimeBucket::from_hour(hour).as_str());
        }
    }

    /// Small limits are honoured (CODE_REVIEW №16); the ceiling still clamps.
    #[test]
    fn limit_clamp_honours_small_requests() {
        assert_eq!(SmartContext::new("k", None, at(12), 0, 1).limit, 1);
        assert_eq!(SmartContext::new("k", None, at(12), 5, 1).limit, 5);
        assert_eq!(SmartContext::new("k", None, at(12), 50, 1).limit, 50);
        assert_eq!(SmartContext::new("k", None, at(12), 500, 1).limit, 200);
    }

    /// The default seed is stable within a day and changes across days (plan
    /// §7.6: «Обновить» passes a timestamp seed instead).
    #[test]
    fn default_seed_stable_per_day() {
        let d1 = NaiveDate::from_ymd_opt(2025, 3, 15).unwrap();
        let d2 = NaiveDate::from_ymd_opt(2025, 3, 16).unwrap();
        assert_eq!(
            SmartContext::default_seed("focus", d1),
            SmartContext::default_seed("focus", d1)
        );
        assert_ne!(
            SmartContext::default_seed("focus", d1),
            SmartContext::default_seed("focus", d2)
        );
        assert_ne!(
            SmartContext::default_seed("focus", d1),
            SmartContext::default_seed("sleep", d1)
        );
    }
}
