//! Only text the Host presents directly. API diagnostics use stable codes and English details.
use serde::Deserialize;
use serde_json::Value;
use std::{collections::BTreeMap, sync::OnceLock};

#[derive(Deserialize)]
pub(super) struct HostLabels {
    pub initial: String,
    pub branch: String,
    pub callback_received: String,
    pub callback_mismatch: String,
    pub callback_incomplete: String,
}

fn catalog() -> &'static BTreeMap<String, HostLabels> {
    static LABELS: OnceLock<BTreeMap<String, HostLabels>> = OnceLock::new();
    LABELS.get_or_init(|| {
        serde_json::from_str(include_str!("../../../config/i18n/host.json"))
            .expect("valid host translations")
    })
}

pub(super) fn for_settings(settings: &Value) -> &'static HostLabels {
    let labels = catalog();
    settings["workbench.language"]
        .as_str()
        .and_then(|lang| labels.get(lang))
        .unwrap_or(&labels["zh-CN"])
}

pub(super) fn is_initial_title(title: &str) -> bool {
    catalog().values().any(|labels| labels.initial == title)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn initial_titles_survive_language_changes_but_custom_titles_stay_distinct() {
        let zh = for_settings(&json!({}));
        let en = for_settings(&json!({"workbench.language": "en-US"}));
        assert_eq!(zh.initial, "新对话");
        assert_eq!(en.initial, "New chat");
        assert!(is_initial_title(&zh.initial) && is_initial_title(&en.initial));
        assert!(!is_initial_title("New chat with notes"));
        assert_eq!(zh.branch, "分支");
        assert_eq!(en.branch, "Branch");
    }
}
