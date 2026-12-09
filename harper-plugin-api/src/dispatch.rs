use serde_json::{Value, json};

use crate::{LanguagePlugin, Request};

/// Handles one JSON request on the plugin side and returns the JSON response.
///
/// `slot` holds the plugin. It stays empty until a request needs the plugin, so that `Info` and
/// `Detect` can be answered without building its dictionary.
pub fn dispatch<P: LanguagePlugin>(slot: &mut Option<P>, request: &[u8]) -> Vec<u8> {
    let response = match serde_json::from_slice::<Request>(request) {
        Ok(req) => handle(slot, req),
        Err(e) => json!({ "err": format!("invalid request: {e}") }),
    };
    serde_json::to_vec(&response).unwrap_or_else(|_| br#"{"err":"serialization failed"}"#.to_vec())
}

fn handle<P: LanguagePlugin>(slot: &mut Option<P>, req: Request) -> Value {
    match req {
        Request::Info => json!({ "ok": P::info() }),
        Request::Detect {
            text,
            english_ratio,
        } => json!({ "ok": P::detect(&text, english_ratio) }),
        // The first request that needs the plugin builds it.
        Request::Lint(r) => json!({ "ok": slot.get_or_insert_with(P::new).lint(r) }),
        Request::LintDescriptions => {
            json!({ "ok": slot.get_or_insert_with(P::new).lint_descriptions() })
        }
        Request::RuleGroups => json!({ "ok": P::rule_groups() }),
        Request::DefaultConfig => json!({ "ok": slot.get_or_insert_with(P::new).default_config() }),
        Request::Words { offset, limit } => {
            json!({ "ok": slot.get_or_insert_with(P::new).words(offset, limit) })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::dispatch;
    use crate::{LanguagePlugin, LintRequest, PluginConfig, PluginInfo, PluginLint};

    struct Counting;

    thread_local! { static CREATED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

    impl LanguagePlugin for Counting {
        fn info() -> PluginInfo {
            PluginInfo {
                id: "t".into(),
                name: "T".into(),
                plugin_version: "0".into(),
                abi: 1,
                harper_core_version: "0".into(),
                dialects: vec![],
                default_dialect: None,
                aliases: vec![],
            }
        }
        fn new() -> Self {
            CREATED.with(|c| c.set(c.get() + 1));
            Self
        }
        fn lint(&mut self, _: LintRequest) -> Vec<PluginLint> {
            vec![]
        }
        fn lint_descriptions(&self) -> BTreeMap<String, String> {
            BTreeMap::new()
        }
        fn default_config(&self) -> PluginConfig {
            BTreeMap::new()
        }
    }

    #[test]
    fn info_does_not_construct_the_plugin() {
        CREATED.with(|c| c.set(0));
        let mut slot: Option<Counting> = None;
        let out = dispatch(&mut slot, br#"{"method":"info"}"#);
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["ok"]["id"], "t");
        assert!(slot.is_none());
        assert_eq!(CREATED.with(|c| c.get()), 0);
    }

    #[test]
    fn detect_does_not_construct_the_plugin() {
        CREATED.with(|c| c.set(0));
        let mut slot: Option<Counting> = None;
        let out = dispatch(
            &mut slot,
            br#"{"method":"detect","params":{"text":"hallo"}}"#,
        );
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["ok"], serde_json::Value::Null);
        assert!(slot.is_none());
        assert_eq!(CREATED.with(|c| c.get()), 0);
    }

    #[test]
    fn plugin_is_constructed_once() {
        CREATED.with(|c| c.set(0));
        let mut slot: Option<Counting> = None;
        for _ in 0..3 {
            dispatch(&mut slot, br#"{"method":"lint","params":{"text":"x"}}"#);
        }
        assert_eq!(CREATED.with(|c| c.get()), 1);
    }

    #[test]
    fn rule_groups_are_empty_by_default_and_do_not_construct_the_plugin() {
        CREATED.with(|c| c.set(0));
        let mut slot: Option<Counting> = None;
        let out = dispatch(&mut slot, br#"{"method":"rule_groups"}"#);
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["ok"], serde_json::json!([]));
        assert_eq!(CREATED.with(|c| c.get()), 0);
    }

    /// A plugin that does not list its words answers `null`; a plugin from before `words`
    /// existed does not know the method and answers with an `invalid request` error. Hosts take
    /// both to mean that the plugin cannot list its words.
    #[test]
    fn words_are_null_by_default_and_unknown_to_older_plugins() {
        let mut slot: Option<Counting> = None;
        let out = dispatch(
            &mut slot,
            br#"{"method":"words","params":{"offset":0,"limit":10}}"#,
        );
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["ok"], serde_json::Value::Null);

        let out = dispatch(&mut slot, br#"{"method":"no_such_method"}"#);
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert!(v["err"].as_str().unwrap().starts_with("invalid request"));
    }

    #[test]
    fn rule_groups_of_a_plugin_that_has_them_are_returned() {
        struct Grouped;
        impl LanguagePlugin for Grouped {
            fn info() -> PluginInfo {
                Counting::info()
            }
            fn new() -> Self {
                Grouped
            }
            fn lint(&mut self, _: LintRequest) -> Vec<PluginLint> {
                Vec::new()
            }
            fn lint_descriptions(&self) -> BTreeMap<String, String> {
                BTreeMap::new()
            }
            fn default_config(&self) -> PluginConfig {
                PluginConfig::new()
            }
            fn rule_groups() -> Vec<crate::RuleGroup> {
                vec![crate::RuleGroup {
                    label: "Commas".into(),
                    description: "About commas.".into(),
                    rules: vec!["A".into(), "B".into()],
                }]
            }
        }
        let mut slot: Option<Grouped> = None;
        let out = dispatch(&mut slot, br#"{"method":"rule_groups"}"#);
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["ok"][0]["label"], "Commas");
        assert_eq!(v["ok"][0]["rules"], serde_json::json!(["A", "B"]));
    }

    #[test]
    fn garbage_yields_an_error_response() {
        let mut slot: Option<Counting> = None;
        for bad in [&b"nope"[..], br#"{"method":"unknown"}"#, b""] {
            let out = String::from_utf8(dispatch(&mut slot, bad)).unwrap();
            assert!(out.starts_with(r#"{"err":"#), "{out}");
        }
    }
}
