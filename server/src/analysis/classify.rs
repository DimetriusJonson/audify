//! Mood and activity tags derived from numeric features (plan §5.6). Tags are
//! explanatory only — the numeric features remain the source of truth.

/// The slice of computed features the classifiers need.
pub struct ClassifyInput<'a> {
    pub bpm: Option<f64>,
    pub energy: f64,
    pub valence: f64,
    pub danceability: f64,
    pub acousticness: f64,
    pub instrumentalness: f64,
    pub major: bool,
    pub genre_family: Option<&'a str>,
}

/// Mood tags: `calm`, `happy`, `melancholic`, `sad`, `aggressive`, `dark`,
/// `uplifting`, `romantic`, `focused`, `party`.
pub fn mood_tags(input: &ClassifyInput) -> Vec<String> {
    let mut tags = Vec::new();

    if input.energy < 0.35 && input.instrumentalness > 0.5 {
        tags.push("calm".into());
    }
    if input.valence > 0.6 && input.energy > 0.4 {
        tags.push("happy".into());
        tags.push("uplifting".into());
    }
    if input.valence < 0.35 {
        tags.push("melancholic".into());
        if input.energy < 0.4 {
            tags.push("sad".into());
        }
    }
    if input.energy > 0.7
        && (input.danceability > 0.5 || input.genre_is("rock") || input.genre_is("metal"))
    {
        tags.push("aggressive".into());
    }
    if input.valence < 0.4 && input.energy < 0.5 && input.acousticness < 0.4 {
        tags.push("dark".into());
    }
    if input.valence > 0.5 && input.energy < 0.5 && input.acousticness > 0.5 {
        tags.push("romantic".into());
    }
    if input.instrumentalness > 0.55 && input.energy > 0.2 && input.energy < 0.6 {
        tags.push("focused".into());
    }
    if input.danceability > 0.65 && input.energy > 0.6 {
        tags.push("party".into());
    }

    tags.sort();
    tags.dedup();
    tags
}

/// Activity tags per the plan's table (simplified conditions).
pub fn activity_tags(input: &ClassifyInput) -> Vec<String> {
    let mut tags = Vec::new();
    let bpm = input.bpm.unwrap_or(0.0);

    if input.energy < 0.2 && bpm < 80.0 && input.acousticness > 0.4 {
        tags.push("sleep".into());
    }
    if input.valence > 0.5 && (0.3..0.6).contains(&input.energy) && (80.0..120.0).contains(&bpm) {
        tags.push("wake_up".into());
    }
    if input.instrumentalness > 0.5
        && (0.2..0.55).contains(&input.energy)
        && (70.0..120.0).contains(&bpm)
    {
        tags.push("focus".into());
    }
    if bpm > 120.0 && input.energy > 0.6 && input.danceability > 0.5 {
        tags.push("workout".into());
    }
    if (0.4..0.75).contains(&input.energy) && (90.0..140.0).contains(&bpm) && input.valence > 0.45 {
        tags.push("commute".into());
    }
    if input.danceability > 0.65 && input.energy > 0.65 && input.valence > 0.55 {
        tags.push("party".into());
    }
    if input.energy < 0.4 && bpm < 100.0 && input.acousticness > 0.3 {
        tags.push("relax".into());
    }

    tags
}

impl ClassifyInput<'_> {
    fn genre_is(&self, family: &str) -> bool {
        self.genre_family == Some(family)
    }
}
