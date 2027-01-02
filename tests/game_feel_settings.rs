use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
#[serde(default)]
struct Settings {
    shake: bool,
    flash: bool,
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            shake: true,
            flash: true,
            extra: Default::default(),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_settings_get_defaults_and_keep_other_fields() {
        let mut settings: Settings = serde_json::from_str(r#"{"fullscreen":true}"#).unwrap();
        assert!(settings.shake && settings.flash);
        settings.flash = false;
        let restored: Settings =
            serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
        assert!(restored.shake && !restored.flash);
        assert_eq!(restored.extra["fullscreen"], true);
    }
}
