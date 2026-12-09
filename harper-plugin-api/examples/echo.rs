//! A tiny made-up language ("Echo") used to test the whole plugin path without shipping a
//! real second language in this repository. It flags the word "teh" and doubled words.

use std::collections::BTreeMap;

use harper_plugin_api::{
    DialectInfo, LanguagePlugin, LintRequest, PluginConfig, PluginInfo, PluginLint,
    PluginSuggestion, RuleGroup, export_plugin,
};

struct Echo;

const ECHO_WORDS: usize = 45_000;

impl LanguagePlugin for Echo {
    fn info() -> PluginInfo {
        PluginInfo {
            id: "xx".into(),
            name: "Echo".into(),
            plugin_version: env!("CARGO_PKG_VERSION").into(),
            abi: harper_plugin_api::ABI_VERSION,
            harper_core_version: "none".into(),
            dialects: vec![DialectInfo {
                id: "std".into(),
                name: "Standard".into(),
                aliases: vec![],
            }],
            default_dialect: Some("std".into()),
            aliases: vec!["Echolalia".into()],
        }
    }

    fn new() -> Self {
        Self
    }

    fn lint(&mut self, req: LintRequest) -> Vec<PluginLint> {
        // Lets tests see how a host copes with a plugin that crashes.
        match req.text.as_str() {
            "panic" => panic!("asked to panic"),
            "oom" => drop(std::hint::black_box(vec![1u8; (1 << 31) - 1])),
            "loop" => loop {
                std::hint::black_box(());
            },
            // Spans no host can show: past the end of the text, and backwards.
            "badspan" => {
                return [(0, 1000), (5, 2)]
                    .into_iter()
                    .map(|span| PluginLint {
                        span,
                        rule: "Teh".into(),
                        kind: "Spelling".into(),
                        message: "Not a real span.".into(),
                        suggestions: vec![],
                        priority: 0,
                    })
                    .collect();
            }
            _ => {}
        }
        match &req.regions {
            None => self.lint_chars(&req, &req.text.chars().collect::<Vec<_>>(), 0),
            Some(regions) => {
                let chars: Vec<char> = req.text.chars().collect();
                regions
                    .iter()
                    .filter(|r| r.start <= r.end && r.end <= chars.len())
                    .flat_map(|r| self.lint_chars(&req, &chars[r.start..r.end], r.start))
                    .collect()
            }
        }
    }

    fn lint_descriptions(&self) -> BTreeMap<String, String> {
        BTreeMap::from([
            ("Teh".into(), "Flags “teh”.".into()),
            ("Repeat".into(), "Flags repeated words.".into()),
        ])
    }

    fn default_config(&self) -> PluginConfig {
        BTreeMap::from([("Teh".into(), Some(true)), ("Repeat".into(), Some(true))])
    }

    fn rule_groups() -> Vec<RuleGroup> {
        vec![RuleGroup {
            label: "Typos".into(),
            description: "Slips of the keyboard.".into(),
            rules: vec!["Teh".into()],
        }]
    }

    /// Echo's "dictionary" is the words `w0` to `w44999` in that order: enough for a host to have
    /// to ask for more than one page.
    fn words(&mut self, offset: usize, limit: usize) -> Option<Vec<String>> {
        Some(
            (offset..(offset + limit).min(ECHO_WORDS))
                .map(|i| format!("w{i}"))
                .collect(),
        )
    }

    /// Echo "recognizes" any text that has the word "teh" in it, so that tests can exercise detection.
    fn detect(text: &str, _english_ratio: Option<f32>) -> Option<f32> {
        text.split_whitespace().any(|w| w == "teh").then_some(0.9)
    }
}

impl Echo {
    /// Lint `chars` (a region of the text) and report spans shifted by `offset`.
    fn lint_chars(&self, req: &LintRequest, chars: &[char], offset: usize) -> Vec<PluginLint> {
        let enabled = |rule: &str| {
            req.config
                .as_ref()
                .and_then(|c| c.get(rule).copied().flatten())
                .unwrap_or(true)
        };
        let mut lints = Vec::new();
        let mut prev: Option<(usize, usize, String)> = None;
        let mut i = 0;
        while i < chars.len() {
            if !chars[i].is_alphabetic() {
                i += 1;
                continue;
            }
            let start = i;
            while i < chars.len() && chars[i].is_alphabetic() {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let lower = word.to_lowercase();
            if enabled("Teh")
                && lower == "teh"
                && !req.user_words.iter().flatten().any(|w| *w == word)
            {
                lints.push(PluginLint {
                    span: (start + offset, i + offset),
                    rule: "Teh".into(),
                    kind: "Spelling".into(),
                    message: "Did you mean “the”?".into(),
                    suggestions: vec![PluginSuggestion::ReplaceWith("the".into())],
                    priority: 63,
                });
            }
            if let Some((ps, _, pw)) = &prev
                && *pw == lower
                && enabled("Repeat")
            {
                lints.push(PluginLint {
                    span: (*ps + offset, i + offset),
                    rule: "Repeat".into(),
                    kind: "Repetition".into(),
                    message: match req.message_language.as_deref() {
                        Some(tag) if tag.starts_with("de") => "Wiederholtes Wort.".into(),
                        _ => "Repeated word.".into(),
                    },
                    suggestions: vec![PluginSuggestion::ReplaceWith(word.clone())],
                    priority: 31,
                });
            }
            prev = Some((start, i, lower));
        }
        lints
    }
}

export_plugin!(Echo);
