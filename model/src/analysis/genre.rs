//! Genre families (plan §5.5): normalizes a raw genre tag (RU/EN aliases)
//! into one of the fixed families used by smart-playlist filters.

pub const FAMILIES: &[&str] = &[
    "pop",
    "rock",
    "metal",
    "electronic",
    "hiphop",
    "rnb",
    "jazz",
    "classical",
    "folk",
    "country",
    "reggae",
    "latin",
    "blues",
    "soul",
    "funk",
    "ambient",
    "soundtrack",
    "vocal",
    "children",
    "unknown",
];

/// Alias table: lowercase tag fragment → family. Matched as substrings after
/// normalization; longer aliases first where overlap matters («heavy metal»
/// must not fall into the «метал» branch before its own row).
const ALIASES: &[(&str, &str)] = &[
    // --- long / disambiguating aliases first -------------------------------
    ("drum and bass", "electronic"),
    ("dnb", "electronic"),
    ("original motion", "soundtrack"),
    ("киномузык", "soundtrack"),
    ("для детей", "children"),
    ("детск", "children"),
    ("children", "children"),
    ("kids", "children"),
    ("heavy metal", "metal"),
    ("neo-soul", "soul"),
    ("neo soul", "soul"),
    ("rhythm and blues", "rnb"),
    ("dancehall", "reggae"),
    ("bossa nova", "jazz"),
    ("new age", "ambient"),
    ("нью эйдж", "ambient"),
    ("synthwave", "electronic"),
    ("electronica", "electronic"),
    // --- electronic ----------------------------------------------------------
    ("электрон", "electronic"),
    ("electro", "electronic"),
    ("techno", "electronic"),
    ("house", "electronic"),
    ("trance", "electronic"),
    ("dubstep", "electronic"),
    ("synth", "electronic"),
    ("idm", "electronic"),
    ("edm", "electronic"),
    ("ambient", "ambient"),
    ("амбиент", "ambient"),
    ("drone", "ambient"),
    ("медитатив", "ambient"),
    // --- hiphop --------------------------------------------------------------
    ("хип-хоп", "hiphop"),
    ("хип хоп", "hiphop"),
    ("хипхоп", "hiphop"),
    ("рэп", "hiphop"),
    ("rap", "hiphop"),
    ("hip-hop", "hiphop"),
    ("hip hop", "hiphop"),
    ("hiphop", "hiphop"),
    ("trap", "hiphop"),
    // --- rock ----------------------------------------------------------------
    ("рок", "rock"),
    ("rock", "rock"),
    ("indie", "rock"),
    ("альтернатив", "rock"),
    ("punk", "rock"),
    ("панк", "rock"),
    // --- metal ---------------------------------------------------------------
    ("метал", "metal"),
    ("metal", "metal"),
    ("darkwave", "metal"),
    ("gothic", "metal"),
    ("готик", "metal"),
    // --- pop -----------------------------------------------------------------
    ("поп", "pop"),
    ("pop", "pop"),
    ("chanson", "pop"),
    ("шансон", "pop"),
    ("европоп", "pop"),
    // --- rnb / soul / funk ----------------------------------------------------
    ("r&b", "rnb"),
    ("rnb", "rnb"),
    ("r'n'b", "rnb"),
    ("соул", "soul"),
    ("soul", "soul"),
    ("funk", "funk"),
    ("фанк", "funk"),
    // --- jazz ----------------------------------------------------------------
    ("джаз", "jazz"),
    ("jazz", "jazz"),
    ("swing", "jazz"),
    ("bebop", "jazz"),
    ("bossa", "jazz"),
    // --- classical -------------------------------------------------------------
    ("классик", "classical"),
    ("classical", "classical"),
    ("оркестр", "classical"),
    ("симфон", "classical"),
    ("камерн", "classical"),
    ("опера", "classical"),
    ("opera", "classical"),
    ("барок", "classical"),
    // --- folk --------------------------------------------------------------------
    ("фолк", "folk"),
    ("folk", "folk"),
    ("народн", "folk"),
    ("этно", "folk"),
    ("ethno", "folk"),
    // --- country -----------------------------------------------------------------
    ("кантри", "country"),
    ("country", "country"),
    // --- reggae --------------------------------------------------------------------
    ("регги", "reggae"),
    ("reggae", "reggae"),
    // --- latin --------------------------------------------------------------------
    ("латин", "latin"),
    ("latin", "latin"),
    ("salsa", "latin"),
    ("bachata", "latin"),
    ("reggaeton", "latin"),
    ("cumbia", "latin"),
    // --- blues ---------------------------------------------------------------------
    ("блюз", "blues"),
    ("blues", "blues"),
    // --- soundtrack ------------------------------------------------------------------
    ("саундтрек", "soundtrack"),
    ("soundtrack", "soundtrack"),
    ("ost", "soundtrack"),
    ("cinematic", "soundtrack"),
];

/// Normalizes a raw genre string into a family. Takes the first confident
/// fragment when the tag lists several genres (`/`, `;`, `,`). Unknown →
/// `"unknown"`.
pub fn family(raw: Option<&str>) -> &'static str {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return "unknown";
    };

    for part in raw.split(['/', ';', ',', '&']) {
        let normalized = part.trim().to_lowercase();
        if normalized.is_empty() {
            continue;
        }
        if let Some(family) = match_fragment(&normalized) {
            return family;
        }
    }
    "unknown"
}

fn match_fragment(normalized: &str) -> Option<&'static str> {
    // Exact alias first.
    for (alias, family) in ALIASES {
        if normalized == *alias {
            return Some(family);
        }
    }
    // Then substring.
    for (alias, family) in ALIASES {
        if normalized.contains(alias) {
            return Some(family);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_russian_and_english() {
        assert_eq!(family(Some("Хип-хоп")), "hiphop");
        assert_eq!(family(Some("hip hop")), "hiphop");
        assert_eq!(family(Some("Электроника")), "electronic");
        assert_eq!(family(Some("Techno")), "electronic");
        assert_eq!(family(Some("Саундтрек")), "soundtrack");
        assert_eq!(family(Some("Classical")), "classical");
        assert_eq!(family(Some("Рок / Поп")), "rock");
        assert_eq!(family(Some("Поп;Рок")), "pop");
        assert_eq!(family(None), "unknown");
        assert_eq!(family(Some("whatever")), "unknown");
    }
}
