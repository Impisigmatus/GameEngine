use std::collections::{BTreeMap, HashMap};

use thiserror::Error;

/// Translated strings for a single language.
#[derive(Clone, Debug)]
pub struct LocaleCatalog {
    locale: String,
    messages: BTreeMap<String, String>,
}

#[derive(Debug, Error)]
pub enum LocaleError {
    #[error("locale identifier must contain letters or digits separated by hyphens")]
    InvalidLocale,
    #[error("translation keys must be nonempty")]
    EmptyKey,
    #[error("invalid translation JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("locale {0:?} has no catalog")]
    UnknownLocale(String),
}

impl LocaleCatalog {
    /// Load a UTF-8 JSON object mapping keys to translated strings.
    pub fn from_json(locale: &str, json: &str) -> Result<Self, LocaleError> {
        if !locale.split('-').all(|segment| {
            !segment.is_empty() && segment.bytes().all(|byte| byte.is_ascii_alphanumeric())
        }) {
            return Err(LocaleError::InvalidLocale);
        }
        let messages: BTreeMap<String, String> = serde_json::from_str(json)?;
        if messages.keys().any(|key| key.trim().is_empty()) {
            return Err(LocaleError::EmptyKey);
        }
        Ok(Self {
            locale: locale.to_ascii_lowercase(),
            messages,
        })
    }

    pub fn locale(&self) -> &str {
        &self.locale
    }
}

/// Resolves translations from the active catalog, then the fallback catalog.
pub struct Localizer {
    fallback: String,
    active: String,
    catalogs: HashMap<String, LocaleCatalog>,
}

impl Localizer {
    /// Start with the supplied catalog as the active and fallback language.
    pub fn new(fallback: LocaleCatalog) -> Self {
        let locale = fallback.locale.clone();
        Self {
            active: locale.clone(),
            fallback: locale.clone(),
            catalogs: HashMap::from([(locale, fallback)]),
        }
    }

    /// Register or replace a catalog. Existing language selections stay active.
    pub fn insert(&mut self, catalog: LocaleCatalog) {
        self.catalogs.insert(catalog.locale.clone(), catalog);
    }

    pub fn locale(&self) -> &str {
        &self.active
    }

    /// Select a loaded language, preserving the previous choice on error.
    pub fn set_locale(&mut self, locale: &str) -> Result<(), LocaleError> {
        let locale = locale.to_ascii_lowercase();
        if !self.catalogs.contains_key(&locale) {
            return Err(LocaleError::UnknownLocale(locale));
        }
        self.active = locale;
        Ok(())
    }

    /// Return the key itself when neither catalog defines a translation.
    pub fn text<'a>(&'a self, key: &'a str) -> &'a str {
        self.catalogs[&self.active]
            .messages
            .get(key)
            .or_else(|| self.catalogs[&self.fallback].messages.get(key))
            .map_or(key, String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_changes_preserve_fallback_and_reject_unknown_catalogs() {
        let en = LocaleCatalog::from_json("en", r#"{"title":"Settings","ok":"OK"}"#).unwrap();
        let ru = LocaleCatalog::from_json("ru", r#"{"title":"Настройки"}"#).unwrap();
        let mut localizer = Localizer::new(en);
        localizer.insert(ru);
        assert_eq!(localizer.text("title"), "Settings");
        localizer.set_locale("RU").unwrap();
        assert_eq!(localizer.text("title"), "Настройки");
        assert_eq!(localizer.text("ok"), "OK");
        assert_eq!(localizer.text("absent"), "absent");
        assert!(localizer.set_locale("de").is_err());
        assert_eq!(localizer.locale(), "ru");
    }
}
