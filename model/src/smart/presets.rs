//! Built-in smart-playlist presets (plan §7.2). Presets live in code, not in
//! the DB: easier to version and test.

use super::context::TimeBucket;

/// Inclusive numeric range; `None` bound = unbounded.
#[derive(Debug, Clone, Copy, Default)]
pub struct Range {
    pub min: Option<f64>,
    pub max: Option<f64>,
}

impl Range {
    pub const fn new(min: Option<f64>, max: Option<f64>) -> Self {
        Self { min, max }
    }

    /// 1.0 when the value is inside the range, otherwise a linear decay with
    /// the given span beyond the border.
    pub fn fit(&self, value: f64, span: f64) -> f64 {
        let span = span.max(1e-6);
        if let Some(min) = self.min
            && value < min
        {
            return (1.0 - (min - value) / span).max(0.0);
        }
        if let Some(max) = self.max
            && value > max
        {
            return (1.0 - (value - max) / span).max(0.0);
        }
        1.0
    }

    pub fn contains(&self, value: f64) -> bool {
        self.min.is_none_or(|min| value >= min) && self.max.is_none_or(|max| value <= max)
    }
}

/// Coarse SQL filters of a preset. Everything is bound as a parameter.
#[derive(Debug, Clone, Default)]
pub struct PresetFilters {
    pub bpm: Range,
    pub energy: Range,
    pub valence: Range,
    pub danceability: Range,
    pub acousticness: Range,
    pub instrumentalness: Range,
    /// LUFS upper bound (quiet tracks only).
    pub loudness_max: Option<f64>,
    /// play_count lower bound (rediscover).
    pub min_play_count: Option<i64>,
    /// Track must have been added within N days (discover).
    pub added_within_days: Option<i64>,
    /// Last play older than N days, or never played (rediscover).
    pub last_played_older_days: Option<i64>,
    /// Genres that never match (morning: metal, …).
    pub exclude_genres: &'static [&'static str],
    /// When non-empty, only these genres match (focus).
    pub include_genres: &'static [&'static str],
}

/// Scoring weights (plan §7.4); they sum to ~1.
#[derive(Debug, Clone, Copy)]
pub struct Weights {
    pub feature_fit: f64,
    pub personal: f64,
    pub bucket: f64,
    pub novelty: f64,
    pub recent: f64,
}

pub struct Preset {
    pub key: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub icon: &'static str,
    pub activities: &'static [&'static str],
    pub time_buckets: &'static [TimeBucket],
    pub filters: PresetFilters,
    pub weights: Weights,
    /// `recent_penalty` horizon in days.
    pub recent_days: u32,
    pub max_per_artist: usize,
    /// Default playlist length when the client does not pass `limit`.
    pub limit: usize,
}

/// All filters empty. Used as `..EMPTY_FILTERS` in presets (const, so the
/// table below can live in a `static`).
const EMPTY_FILTERS: PresetFilters = PresetFilters {
    bpm: Range { min: None, max: None },
    energy: Range { min: None, max: None },
    valence: Range { min: None, max: None },
    danceability: Range { min: None, max: None },
    acousticness: Range { min: None, max: None },
    instrumentalness: Range { min: None, max: None },
    loudness_max: None,
    min_play_count: None,
    added_within_days: None,
    last_played_older_days: None,
    exclude_genres: &[],
    include_genres: &[],
};

/// All presets in UI order.
pub fn all() -> &'static [Preset] {
    &PRESETS
}

static PRESETS: [Preset; 10] = [
    Preset {
        key: "morning",
        title: "Утро",
        description: "Мягкий старт дня: спокойный темп и светлое настроение",
        icon: "sunrise",
        activities: &["wake_up"],
        time_buckets: &[TimeBucket::Morning],
        filters: PresetFilters {
            bpm: Range { min: Some(70.0), max: Some(120.0) },
            energy: Range { min: Some(0.25), max: Some(0.65) },
            valence: Range { min: Some(0.45), max: None },
            acousticness: Range { min: Some(0.2), max: None },
            exclude_genres: &["metal"],
            ..EMPTY_FILTERS
        },
        weights: Weights {
            feature_fit: 0.55,
            personal: 0.15,
            bucket: 0.20,
            novelty: 0.10,
            recent: 0.20,
        },
        recent_days: 30,
        max_per_artist: 3,
        limit: 50,
    },
    Preset {
        key: "focus",
        title: "Фокус",
        description: "Инструментальное и ровное для работы",
        icon: "target",
        activities: &["focus"],
        time_buckets: &[TimeBucket::Day, TimeBucket::Morning],
        filters: PresetFilters {
            bpm: Range { min: Some(70.0), max: Some(120.0) },
            energy: Range { min: Some(0.2), max: Some(0.6) },
            instrumentalness: Range { min: Some(0.4), max: None },
            danceability: Range { min: None, max: Some(0.75) },
            include_genres: &["ambient", "classical", "electronic", "jazz"],
            ..EMPTY_FILTERS
        },
        weights: Weights {
            feature_fit: 0.65,
            personal: 0.10,
            bucket: 0.15,
            novelty: 0.10,
            recent: 0.15,
        },
        recent_days: 21,
        max_per_artist: 3,
        limit: 50,
    },
    Preset {
        key: "workout",
        title: "Тренировка",
        description: "Быстрый темп и высокая энергия для спорта",
        icon: "dumbbell",
        activities: &["workout"],
        time_buckets: &[TimeBucket::Day, TimeBucket::Evening, TimeBucket::Morning],
        filters: PresetFilters {
            bpm: Range { min: Some(120.0), max: Some(180.0) },
            energy: Range { min: Some(0.6), max: None },
            danceability: Range { min: Some(0.5), max: None },
            valence: Range { min: Some(0.4), max: None },
            exclude_genres: &["ambient", "classical"],
            ..EMPTY_FILTERS
        },
        weights: Weights {
            feature_fit: 0.60,
            personal: 0.15,
            bucket: 0.10,
            novelty: 0.15,
            recent: 0.20,
        },
        recent_days: 14,
        max_per_artist: 1,
        limit: 40,
    },
    Preset {
        key: "commute",
        title: "Дорога",
        description: "Живой Middle-of-the-road для поездок",
        icon: "car",
        activities: &["commute"],
        time_buckets: &[TimeBucket::Morning, TimeBucket::Evening, TimeBucket::Day],
        filters: PresetFilters {
            bpm: Range { min: Some(90.0), max: Some(140.0) },
            energy: Range { min: Some(0.4), max: Some(0.8) },
            valence: Range { min: Some(0.4), max: None },
            ..EMPTY_FILTERS
        },
        weights: Weights {
            feature_fit: 0.45,
            personal: 0.20,
            bucket: 0.20,
            novelty: 0.15,
            recent: 0.20,
        },
        recent_days: 21,
        max_per_artist: 3,
        limit: 50,
    },
    Preset {
        key: "evening",
        title: "Вечер",
        description: "Спокойный отдых после дня",
        icon: "moon",
        activities: &["relax"],
        time_buckets: &[TimeBucket::Evening],
        filters: PresetFilters {
            bpm: Range { min: Some(60.0), max: Some(105.0) },
            energy: Range { min: Some(0.15), max: Some(0.5) },
            acousticness: Range { min: Some(0.3), max: None },
            valence: Range { min: Some(0.25), max: Some(0.75) },
            ..EMPTY_FILTERS
        },
        weights: Weights {
            feature_fit: 0.50,
            personal: 0.15,
            bucket: 0.20,
            novelty: 0.15,
            recent: 0.20,
        },
        recent_days: 30,
        max_per_artist: 3,
        limit: 50,
    },
    Preset {
        key: "night",
        title: "Ночь",
        description: "Тихое и медитативное перед сном",
        icon: "stars",
        activities: &["sleep"],
        time_buckets: &[TimeBucket::Night],
        filters: PresetFilters {
            bpm: Range { min: Some(50.0), max: Some(90.0) },
            energy: Range { min: None, max: Some(0.35) },
            loudness_max: Some(-18.0),
            ..EMPTY_FILTERS
        },
        weights: Weights {
            feature_fit: 0.60,
            personal: 0.10,
            bucket: 0.15,
            novelty: 0.15,
            recent: 0.15,
        },
        recent_days: 30,
        max_per_artist: 3,
        limit: 40,
    },
    Preset {
        key: "party",
        title: "Вечеринка",
        description: "Танцевальное и весёлое, максимум разнообразия",
        icon: "sparkles",
        activities: &["party"],
        time_buckets: &[TimeBucket::Evening, TimeBucket::Night],
        filters: PresetFilters {
            bpm: Range { min: Some(110.0), max: Some(140.0) },
            danceability: Range { min: Some(0.65), max: None },
            energy: Range { min: Some(0.6), max: None },
            valence: Range { min: Some(0.5), max: None },
            ..EMPTY_FILTERS
        },
        weights: Weights {
            feature_fit: 0.55,
            personal: 0.15,
            bucket: 0.10,
            novelty: 0.20,
            recent: 0.25,
        },
        recent_days: 14,
        max_per_artist: 1,
        limit: 50,
    },
    Preset {
        key: "rainy_day",
        title: "Дождливый день",
        description: "Меланхоличное и тёплое для серой погоды",
        icon: "cloud-rain",
        activities: &["relax"],
        time_buckets: &[TimeBucket::Day, TimeBucket::Evening],
        filters: PresetFilters {
            valence: Range { min: None, max: Some(0.45) },
            acousticness: Range { min: Some(0.35), max: None },
            bpm: Range { min: None, max: Some(100.0) },
            energy: Range { min: None, max: Some(0.5) },
            ..EMPTY_FILTERS
        },
        weights: Weights {
            feature_fit: 0.60,
            personal: 0.15,
            bucket: 0.10,
            novelty: 0.10,
            recent: 0.20,
        },
        recent_days: 30,
        max_per_artist: 3,
        limit: 40,
    },
    Preset {
        key: "rediscover",
        title: "Переоткрыть",
        description: "То, что давно не слушалось, но уже знакомое",
        icon: "rotate-ccw",
        activities: &[],
        time_buckets: &[
            TimeBucket::Night,
            TimeBucket::Morning,
            TimeBucket::Day,
            TimeBucket::Evening,
        ],
        filters: PresetFilters {
            min_play_count: Some(2),
            last_played_older_days: Some(90),
            ..EMPTY_FILTERS
        },
        weights: Weights {
            feature_fit: 0.10,
            personal: 0.30,
            bucket: 0.10,
            novelty: 0.50,
            recent: 0.00,
        },
        recent_days: 90,
        max_per_artist: 2,
        limit: 50,
    },
    Preset {
        key: "discover",
        title: "Новинки",
        description: "Свежие треки последней библиотеки",
        icon: "sprout",
        activities: &[],
        time_buckets: &[
            TimeBucket::Night,
            TimeBucket::Morning,
            TimeBucket::Day,
            TimeBucket::Evening,
        ],
        filters: PresetFilters { added_within_days: Some(30), ..EMPTY_FILTERS },
        weights: Weights {
            feature_fit: 0.20,
            personal: 0.05,
            bucket: 0.10,
            novelty: 0.60,
            recent: 0.00,
        },
        recent_days: 30,
        max_per_artist: 3,
        limit: 50,
    },
];

pub fn by_key(key: &str) -> Option<&'static Preset> {
    all().iter().find(|p| p.key == key)
}
