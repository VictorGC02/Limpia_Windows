use serde::Deserialize;
use std::collections::HashMap;

use crate::i18n::Language;

pub const LATEST_CHANGELOG_JSON: &str = include_str!("Changelog-1.3.5.json");

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ChangelogEntry {
    pub priority: u32,
    pub category: String,
    pub title: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangelogDoc {
    pub version: String,
    pub date: String,
    pub summary: String,
    pub entries: Vec<ChangelogEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LocalizedBlock {
    #[serde(default)]
    summary: String,
    #[serde(default, alias = "entries")]
    changes: Vec<ChangelogEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawChangelogJson {
    version: String,
    #[serde(default)]
    date: String,
    #[serde(default)]
    default_locale: String,
    #[serde(default)]
    summary: String,
    #[serde(default, alias = "entries")]
    changes: Vec<ChangelogEntry>,
    #[serde(default)]
    locales: HashMap<String, LocalizedBlock>,
}

pub fn load_embedded_changelog(lang: Language) -> ChangelogDoc {
    parse_changelog_json_for_lang(LATEST_CHANGELOG_JSON, lang).unwrap_or_else(|_| ChangelogDoc {
        version: crate::APP_VERSION.to_string(),
        date: String::new(),
        summary: String::new(),
        entries: Vec::new(),
    })
}

/// Parsea `Changelog-X.X.X.json` seleccionando el bloque del idioma solicitado (`lang.code()`),
/// con *fallback* automático al `defaultLocale` y a los campos raíz en inglés si falta la traducción.
pub fn parse_changelog_json_for_lang(json: &str, lang: Language) -> Result<ChangelogDoc, String> {
    parse_changelog_json_for_code(json, lang.code())
}

pub fn parse_changelog_json_for_code(json: &str, locale_code: &str) -> Result<ChangelogDoc, String> {
    let clean = json.trim_start_matches('\u{feff}');
    let raw: RawChangelogJson =
        serde_json::from_str(clean).map_err(|e| format!("Invalid changelog JSON: {e}"))?;

    let fallback_key = if raw.default_locale.is_empty() {
        "en"
    } else {
        raw.default_locale.as_str()
    };

    let selected = raw
        .locales
        .get(locale_code)
        .or_else(|| raw.locales.get(fallback_key));

    let (summary, mut entries) = if let Some(block) = selected {
        let sum = if block.summary.is_empty() {
            raw.summary.clone()
        } else {
            block.summary.clone()
        };
        let list = if block.changes.is_empty() {
            raw.changes.clone()
        } else {
            block.changes.clone()
        };
        (sum, list)
    } else {
        (raw.summary, raw.changes)
    };

    entries.sort_by_key(|e| e.priority);
    Ok(ChangelogDoc {
        version: raw.version,
        date: raw.date,
        summary,
        entries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_embedded_changelog_135_json_in_en_es_and_fallback() {
        let doc_en = parse_changelog_json_for_lang(LATEST_CHANGELOG_JSON, Language::En)
            .expect("Changelog-1.3.5.json (en) must parse cleanly");
        let doc_es = parse_changelog_json_for_lang(LATEST_CHANGELOG_JSON, Language::Es)
            .expect("Changelog-1.3.5.json (es) must parse cleanly");
        let doc_fb = parse_changelog_json_for_code(LATEST_CHANGELOG_JSON, "fr")
            .expect("Fallback to default locale must succeed");

        assert_eq!(doc_en.version, "1.3.5");
        assert_eq!(doc_es.version, "1.3.5");
        assert_eq!(doc_en.date, "2026-12-02");
        assert_ne!(doc_en.summary, doc_es.summary);
        assert_eq!(doc_fb.summary, doc_en.summary);
        assert_eq!(doc_en.entries.len(), doc_es.entries.len());
        assert!(!doc_en.entries.is_empty());

        for legacy in [
            "Changelog-1.1.4.json",
            "Changelog-1.3.0.json",
            "Changelog-1.3.1.json",
            "Changelog-1.3.2.json",
            "Changelog-1.3.3.json",
            "Changelog-1.3.4.json",
        ] {
            let old_changelog = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src")
                .join(legacy);
            assert!(
                !old_changelog.exists(),
                "Previous {legacy} must be removed in v1.3.5"
            );
        }

        for doc in [&doc_en, &doc_es] {
            for forbidden in ["rust", "direct2d", "directwrite", "win32"] {
                assert!(
                    !doc.summary.to_ascii_lowercase().contains(forbidden),
                    "Changelog summary must not mention {forbidden}"
                );
                for entry in &doc.entries {
                    assert!(
                        !entry.title.to_ascii_lowercase().contains(forbidden)
                            && !entry.detail.to_ascii_lowercase().contains(forbidden),
                        "Changelog entry must not mention {forbidden}"
                    );
                }
            }
        }

        for (idx, entry) in doc_es.entries.iter().enumerate() {
            assert_eq!(entry.priority, (idx + 1) as u32);
            assert!(!entry.title.is_empty());
            assert!(!entry.detail.is_empty());
            assert!(matches!(
                entry.category.as_str(),
                "architecture" | "ui" | "performance" | "bugfix" | "feature"
            ));
        }
    }

    #[test]
    fn rejects_malformed_changelog_json() {
        assert!(parse_changelog_json_for_lang("{ invalid json", Language::Es).is_err());
    }
}
