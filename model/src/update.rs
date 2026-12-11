use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// Startup check fires after this delay so the first paint is not competing with a request.
pub const STARTUP_UPDATE_DELAY_MS: u32 = 1200;

/// Key of the version dismissed with "Not now"; it stays skipped until a newer release.
pub const DISMISSED_VERSION_KEY: &str = "update.dismissedVersion";

/// Release notes of the announce JSON `notes_i18n` field, keyed by locale.
pub type UpdateNotes = HashMap<String, String>;

/// Announced release, in the shape the desktop shell hands to the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub version: String,
    /// Manifest `notes`, the fallback of every locale.
    pub notes: Option<String>,
    /// Localized notes of `latest.json > notes_i18n`, when the release provides them.
    pub notes_i18n: Option<UpdateNotes>,
}

/// Answer of a check: the running version plus what the endpoint announced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateCheck {
    pub current_version: String,
    pub update: Option<UpdateInfo>,
}

/// Download progress of the announced package, in the shape the plugin reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateProgress {
    /// First chunk received; `total` is the package size when the host reports it.
    Started { total: Option<u64> },
    /// Another chunk received.
    Progress { chunk: u64 },
    /// The package is downloaded and the installer owns the rest.
    Finished,
}

/// How an update attempt failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateFailure {
    /// This build cannot update at all: no endpoint, plain HTTP endpoint, unsupported OS.
    Unavailable,
    /// The endpoint answered but has no release for this platform yet.
    NotFound,
    /// The updater was reachable but the check or the download failed.
    Failed,
}

/// Lifecycle of the in-app updater, mirrored by the banner and the navbar button. A failed
/// attempt leaves this cycle: it is reported by the message banner instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdatePhase {
    Idle,
    Checking,
    Available,
    Downloading,
    Installing,
    Ready,
}

impl UpdatePhase {
    /// Phases that already own a running check, download or installer.
    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            UpdatePhase::Checking | UpdatePhase::Downloading | UpdatePhase::Installing
        )
    }
}

/// Sanitizes the extra `notes_i18n` object of the update manifest. The JSON comes from the
/// network, so only non-empty string values are kept; anything else is ignored.
pub fn normalize_update_notes(value: Option<&serde_json::Value>) -> Option<UpdateNotes> {
    let entries = value?.as_object()?;
    let notes: UpdateNotes = entries
        .iter()
        .filter_map(|(locale, text)| {
            let text = text.as_str()?;
            (!text.trim().is_empty()).then(|| (locale.clone(), text.to_owned()))
        })
        .collect();
    (!notes.is_empty()).then_some(notes)
}

/// Picks the notes of the active locale, then English, then the manifest's own `notes` field,
/// stripping the HTML tags a release body may carry.
pub fn localized_update_notes(
    notes: Option<&UpdateNotes>,
    fallback: Option<&str>,
    locale: &str,
) -> Option<String> {
    let trimmed = |text: &String| (!text.trim().is_empty()).then_some(text.clone());
    if let Some(text) = notes.and_then(|notes| notes.get(locale)).and_then(trimmed) {
        return normalize_update_text(Some(&text));
    }
    if let Some(text) = notes.and_then(|notes| notes.get("en")).and_then(trimmed) {
        return normalize_update_text(Some(&text));
    }
    normalize_update_text(fallback)
}

/// Strips HTML tags the release body may contain, collapsing whitespace runs to one space.
pub fn normalize_update_text(notes: Option<&str>) -> Option<String> {
    let notes = notes?;
    let mut stripped = String::with_capacity(notes.len());
    let mut in_tag = false;
    for ch in notes.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => stripped.push(ch),
            _ => {}
        }
    }
    let normalized = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    (!normalized.is_empty()).then_some(normalized)
}

/// Percent of the download already received. A missing or zero content length keeps the bar
/// empty, so an unreported size never fakes a full progress.
pub fn download_percent(downloaded: u64, total: Option<u64>) -> u64 {
    let Some(total) = total else {
        return 0;
    };
    if total == 0 || downloaded == 0 {
        return 0;
    }
    ((downloaded * 100 + total / 2) / total).min(100)
}

/// Dismissing hides exactly the announced version; a newer release is reported again.
pub fn is_dismissed_version(dismissed: Option<&str>, candidate: &str) -> bool {
    dismissed.is_some_and(|value| value == candidate)
}

/// Groups the plugin's error text into what the UI can explain.
pub fn classify_update_failure(message: &str) -> UpdateFailure {
    let text = message.to_lowercase();
    if text.contains("does not have any endpoints")
        || text.contains("secure protocol")
        || text.contains("unsupported os")
        || text.contains("unsupported application architecture")
    {
        UpdateFailure::Unavailable
    } else if text.contains("could not fetch a valid release json")
        || text.contains("not found in the response")
        || text.contains("were found in the response")
    {
        UpdateFailure::NotFound
    } else {
        UpdateFailure::Failed
    }
}

/// Text of whatever the updater reported, so an empty error still reads as a failure.
pub fn update_failure_message(error: &str, fallback: &str) -> String {
    let text = error.trim();
    if text.is_empty() {
        fallback.to_owned()
    } else {
        text.to_owned()
    }
}

/// Windows installers are launched after the app exits and relaunch it themselves, so the UI
/// must not offer its own restart there.
pub fn is_windows_user_agent(user_agent: &str) -> bool {
    user_agent.to_lowercase().contains("windows")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn notes_keep_only_string_values() {
        let notes = normalize_update_notes(Some(&json!({
            "ru": "Добавлено",
            "en": "  Added  ",
            "de": "   ",
            "ja": 7,
        })));
        let notes = notes.expect("two locales kept");
        assert_eq!(notes.len(), 2);
        assert_eq!(notes.get("ru"), Some(&"Добавлено".to_owned()));
        assert_eq!(normalize_update_notes(Some(&json!("text"))), None);
        assert_eq!(normalize_update_notes(None), None);
    }

    #[test]
    fn notes_follow_locale_then_english_then_manifest() {
        let notes = normalize_update_notes(Some(&json!({ "ru": "<p>Добавлено</p>", "en": "<p>Added</p>" })));
        assert_eq!(
            localized_update_notes(notes.as_ref(), Some("fallback"), "ru"),
            Some("Добавлено".to_owned())
        );
        assert_eq!(
            localized_update_notes(notes.as_ref(), Some("fallback"), "de"),
            Some("Added".to_owned())
        );
        assert_eq!(
            localized_update_notes(None, Some("<ul><li>Added</li> <li>x</li></ul>"), "ru"),
            Some("Added x".to_owned())
        );
        assert_eq!(localized_update_notes(None, Some("<p></p>"), "ru"), None);
    }

    #[test]
    fn percent_needs_a_known_total() {
        assert_eq!(download_percent(50, Some(200)), 25);
        assert_eq!(download_percent(199, Some(200)), 100);
        assert_eq!(download_percent(300, Some(200)), 100);
        assert_eq!(download_percent(10, Some(0)), 0);
        assert_eq!(download_percent(10, None), 0);
        assert_eq!(download_percent(0, Some(100)), 0);
    }

    #[test]
    fn failure_codes_split_updater_errors() {
        assert_eq!(
            classify_update_failure("Updater does not have any endpoints set."),
            UpdateFailure::Unavailable
        );
        assert_eq!(
            classify_update_failure("The configured updater endpoint must use a secure protocol."),
            UpdateFailure::Unavailable
        );
        assert_eq!(
            classify_update_failure("Could not fetch a valid release JSON from the remote"),
            UpdateFailure::NotFound
        );
        assert_eq!(
            classify_update_failure(
                "the platform `linuxubuntu20_04` was not found in the response `platforms` object"
            ),
            UpdateFailure::NotFound
        );
        assert_eq!(
            classify_update_failure("File not found: /tmp/x"),
            UpdateFailure::Failed
        );
        assert_eq!(update_failure_message("  ", "Error"), "Error");
        assert_eq!(update_failure_message(" broken ", "Error"), "broken");
    }

    #[test]
    fn dismissed_version_only_matches_itself() {
        assert!(is_dismissed_version(Some("0.7.0"), "0.7.0"));
        assert!(!is_dismissed_version(Some("0.6.3"), "0.7.0"));
        assert!(!is_dismissed_version(None, "0.7.0"));
    }

    #[test]
    fn busy_phases_own_a_running_attempt() {
        assert!(UpdatePhase::Checking.is_busy());
        assert!(UpdatePhase::Downloading.is_busy());
        assert!(UpdatePhase::Installing.is_busy());
        assert!(!UpdatePhase::Available.is_busy());
        assert!(!UpdatePhase::Ready.is_busy());
    }

    #[test]
    fn windows_is_detected_from_the_user_agent() {
        assert!(is_windows_user_agent(
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36"
        ));
        assert!(!is_windows_user_agent("Mozilla/5.0 (X11; Linux x86_64)"));
    }
}
