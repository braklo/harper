//! Connects `harper-ls` to language plugins (WebAssembly modules, see `harper-plugin-api`). All
//! `plugins` feature handling lives in this file; the rest of `harper-ls` only sees
//! [`PluginRegistry`] and [`PluginLinter`].

use harper_core::Token;
use harper_core::parsers::Parser;

/// Harper's parser for a document in a plugin language, saying that the text is not English.
///
/// `harper-ls` still builds a [`harper_core::Document`] for such a document, for its text, its
/// positions and the lints the user ignored. The plugin lints the text with parsers of its own,
/// so the English part-of-speech tagger and chunker that `Document` would run over the words
/// have nothing to do here ([`Parser::is_english`]).
pub struct NotEnglish(pub Box<dyn Parser>);

impl Parser for NotEnglish {
    fn parse(&self, source: &[char]) -> Vec<Token> {
        self.0.parse(source)
    }

    fn is_english(&self) -> bool {
        false
    }
}

/// The format a plugin is asked to parse a whole document of an editor `languageId` in, or `None`
/// when the plugin gets only parts of it: the comments of source code, the text of TeX, HTML,
/// AsciiDoc or a commit message. Harper's own parser finds those parts, and the plugin is sent
/// them as `regions`.
pub fn plugin_format(language_id: &str) -> Option<&'static str> {
    match language_id {
        "markdown" | "quarto" => Some("markdown"),
        "org" => Some("org"),
        "typst" => Some("typst"),
        "plaintext" | "text" | "mail" => Some("plain"),
        _ => None,
    }
}

/// Below this many words the language of a document is not guessed.
const MIN_WORDS_FOR_LANGUAGE_DETECTION: usize = 10;

/// The language to check a document in: the configured one, or for `auto` the language of the
/// text, once there is enough of it to tell (earlier: whatever it was before, else `fallback`).
/// Only prose is looked at (`text` is the prose: for source code, its comments); anything else
/// stays English unless a language is configured.
pub fn choose_language(
    plugins: &PluginRegistry,
    configured: &str,
    fallback: &str,
    is_prose: bool,
    text: &str,
    previous: Option<String>,
    plugin_dir: &std::path::Path,
) -> String {
    if configured == "en" {
        return "en".to_owned();
    }
    if configured != "auto" {
        return plugins
            .resolve(configured, plugin_dir)
            .unwrap_or_else(|| configured.to_owned());
    }

    if is_prose && text.split_whitespace().count() >= MIN_WORDS_FOR_LANGUAGE_DETECTION {
        return plugins
            .detect(text, plugin_dir)
            .unwrap_or_else(|| "en".to_owned());
    }
    if let Some(previous) = previous {
        return previous;
    }
    if !is_prose || fallback == "en" {
        return "en".to_owned();
    }
    plugins
        .resolve(fallback, plugin_dir)
        .unwrap_or_else(|| fallback.to_owned())
}

#[cfg(feature = "plugins")]
mod imp {
    use std::collections::{BTreeMap, HashMap};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::SystemTime;

    use harper_core::linting::{FlatConfig, Lint};
    use harper_plugin_api::{LintRequest, PluginConfig, plugin_to_lint};
    use harper_plugin_host::{LoadedPlugin, PluginHost};
    use tracing::{error, warn};

    /// Finds and loads plugins on demand. Shared by all documents.
    pub struct PluginRegistry {
        host: Option<PluginHost>,
        state: Mutex<State>,
    }

    #[derive(Default)]
    struct State {
        /// Each plugin with the modification time of its file, so that a replaced file (a new
        /// version from `harper-cli plugin install`) is loaded again.
        loaded: HashMap<PathBuf, (Option<SystemTime>, Arc<LoadedPlugin>)>,
        /// Files that failed to load, with their modification time, so that each document update
        /// does not log the same error and a fixed file is tried again.
        failed: HashMap<PathBuf, Option<SystemTime>>,
    }

    impl PluginRegistry {
        pub fn new() -> Self {
            let host = PluginHost::new()
                .map_err(|e| error!("Could not start the plugin runtime: {e}"))
                .ok();
            Self {
                host,
                state: Mutex::default(),
            }
        }

        /// Forget load failures, so that a fixed or newly added plugin is tried again.
        pub fn retry_failed(&self) {
            self.lock().failed.clear();
        }

        fn lock(&self) -> std::sync::MutexGuard<'_, State> {
            self.state.lock().unwrap_or_else(|e| e.into_inner())
        }

        /// Loads `<dir>/harper-<language>.wasm` the first time it is needed, and again after the
        /// file changed.
        fn load(&self, language: &str, dir: &Path) -> Option<Arc<LoadedPlugin>> {
            let host = self.host.as_ref()?;
            let path = dir.join(format!("harper-{language}.wasm"));

            let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            let mut state = self.lock();
            if let Some((at, p)) = state.loaded.get(&path) {
                if *at == modified {
                    return Some(p.clone());
                }
                // The file changed or is gone: forget the old plugin.
                state.loaded.remove(&path);
            }
            if state.failed.get(&path) == Some(&modified) {
                return None;
            }
            if !path.exists() {
                warn!(
                    "Language `{language}` is configured, but there is no plugin at {}.",
                    path.display()
                );
                state.failed.insert(path, modified);
                return None;
            }

            let cache = harper_plugin_host::default_cache_dir();
            let loaded = match &cache {
                Some(cache) => host.load_file_cached(&path, cache),
                None => host.load_file(&path),
            };
            match loaded {
                Ok(plugin) if plugin.info().id == language => {
                    let plugin = Arc::new(plugin);
                    state.loaded.insert(path, (modified, plugin.clone()));
                    Some(plugin)
                }
                Ok(plugin) => {
                    error!(
                        "{} is a plugin for `{}`, not `{language}`.",
                        path.display(),
                        plugin.info().id
                    );
                    state.failed.insert(path, modified);
                    None
                }
                Err(e) => {
                    error!("Could not load plugin {}: {e}", path.display());
                    state.failed.insert(path, modified);
                    None
                }
            }
        }

        /// The id of the installed plugin that `name` names: its id, its name, one of its aliases
        /// or dialects (`de`, `Deutsch`, `German`, `Swiss`, ...). The plugins say what they
        /// answer to, so harper-ls needs no list of languages.
        pub fn resolve(&self, name: &str, dir: &Path) -> Option<String> {
            if dir.join(format!("harper-{name}.wasm")).exists() {
                return Some(name.to_owned());
            }
            harper_plugin_host::discover(dir)
                .into_iter()
                .find_map(|path| {
                    let id = path
                        .file_stem()?
                        .to_str()?
                        .strip_prefix("harper-")?
                        .to_owned();
                    let plugin = self.load(&id, dir)?;
                    plugin.info().answers_to(name).then_some(id)
                })
        }

        /// Which installed plugin recognizes `text` as its language, if any: the one that is
        /// surest, and at least 50 % sure. Loads the plugins in `dir` (once; they are kept), but
        /// asking does not make them build their dictionaries.
        pub fn detect(&self, text: &str, dir: &Path) -> Option<String> {
            // The start of a document says enough, and keeps this cheap on every edit.
            let sample: String = text.chars().take(4000).collect();
            // The same for every plugin, so it is worked out once.
            let english_ratio = harper_plugin_host::english_ratio(&sample);

            harper_plugin_host::discover(dir)
                .into_iter()
                .filter_map(|path| {
                    let name = path.file_stem()?.to_str()?;
                    let id = name.strip_prefix("harper-")?.to_owned();
                    let plugin = self.load(&id, dir)?;
                    let confidence = plugin
                        .detect_with_ratio(&sample, english_ratio)
                        .ok()
                        .flatten()?;
                    (confidence >= 0.5).then_some((id, confidence))
                })
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(id, _)| id)
        }

        pub fn linter_for(
            &self,
            language: &str,
            dir: &Path,
            format: &'static str,
            config: &FlatConfig,
            user_words: Vec<String>,
            dialects: &[&str],
        ) -> Option<PluginLinter> {
            let plugin = self.load(language, dir)?;
            // The first of the names that is one of the plugin's dialects: the `dialect`
            // setting, then the configured language (`"Swiss"`, `"de-CH"`).
            let dialect = dialects
                .iter()
                .find_map(|name| plugin.info().dialect_named(name).map(|d| d.id.clone()));
            // `FlatConfig` serializes as a plain `rule -> Option<bool>` map, as does `PluginConfig`.
            let config = serde_json::to_value(config)
                .and_then(serde_json::from_value::<PluginConfig>)
                .unwrap_or_default();
            Some(PluginLinter {
                plugin,
                format,
                config,
                user_words,
                regions: None,
                dialect,
            })
        }
    }

    /// A plugin together with the per-document settings it lints with.
    #[derive(Clone)]
    pub struct PluginLinter {
        plugin: Arc<LoadedPlugin>,
        format: &'static str,
        config: PluginConfig,
        user_words: Vec<String>,
        /// When set, only these character ranges are linted (code comments).
        regions: Option<Vec<(usize, usize)>>,
        /// The plugin's id of the dialect to lint in; `None` for its default.
        dialect: Option<String>,
    }

    impl PluginLinter {
        /// The dialect the plugin is asked to lint in.
        #[cfg(test)]
        pub fn dialect(&self) -> Option<&str> {
            self.dialect.as_deref()
        }

        /// Lint only the given `(start, end)` character ranges of the document, as plain text.
        pub fn with_regions(mut self, regions: Vec<(usize, usize)>) -> Self {
            self.regions = Some(regions);
            self
        }

        /// What each of the plugin's rules is about, by rule name.
        pub fn rule_descriptions(&self) -> BTreeMap<String, String> {
            self.plugin.lint_descriptions().unwrap_or_else(|e| {
                error!("Plugin failed to describe its rules: {e}");
                BTreeMap::new()
            })
        }

        /// Lints grouped by the rule that produced them, like `LintGroup::organized_lints`.
        pub fn organized_lints(&self, text: &str) -> BTreeMap<String, Vec<Lint>> {
            let mut out = BTreeMap::<String, Vec<Lint>>::new();

            // The plugin is shared between documents, so the words go with the request.
            let mut req = LintRequest::plain(text);
            req.user_words = Some(self.user_words.clone());
            req.format = self.format.to_owned();
            req.config = Some(self.config.clone());
            req.dialect = self.dialect.clone();
            req.message_language = harper_plugin_host::message_language_from_env();
            if let Some(regions) = &self.regions {
                if regions.is_empty() {
                    return out;
                }
                req.regions = Some(
                    regions
                        .iter()
                        .map(|&(start, end)| harper_plugin_api::Region {
                            start,
                            end,
                            format: "plain".to_owned(),
                        })
                        .collect(),
                );
            }

            match self.plugin.lint(&req) {
                Ok(lints) => {
                    for lint in lints {
                        out.entry(lint.rule.clone())
                            .or_default()
                            .push(plugin_to_lint(&lint));
                    }
                }
                Err(e) => error!("Plugin failed while linting: {e}"),
            }
            out
        }
    }
}

#[cfg(feature = "plugins")]
pub use imp::{PluginLinter, PluginRegistry};

/// Stand-ins so that the rest of the crate compiles without the `plugins` feature.
/// A language other than English then simply has no linter.
#[cfg(not(feature = "plugins"))]
mod stub {
    use std::collections::BTreeMap;
    use std::path::Path;

    use harper_core::linting::{FlatConfig, Lint};

    pub struct PluginRegistry;

    impl PluginRegistry {
        pub fn new() -> Self {
            Self
        }

        pub fn retry_failed(&self) {}

        pub fn detect(&self, _text: &str, _dir: &Path) -> Option<String> {
            None
        }

        pub fn resolve(&self, _name: &str, _dir: &Path) -> Option<String> {
            None
        }

        pub fn linter_for(
            &self,
            language: &str,
            _dir: &Path,
            _format: &'static str,
            _config: &FlatConfig,
            _user_words: Vec<String>,
            _dialects: &[&str],
        ) -> Option<PluginLinter> {
            tracing::warn!(
                "Language `{language}` needs plugin support, which this build of harper-ls lacks."
            );
            None
        }
    }

    #[derive(Clone)]
    pub struct PluginLinter;

    impl PluginLinter {
        pub fn with_regions(self, _regions: Vec<(usize, usize)>) -> Self {
            self
        }

        pub fn rule_descriptions(&self) -> BTreeMap<String, String> {
            BTreeMap::new()
        }

        pub fn organized_lints(&self, _text: &str) -> BTreeMap<String, Vec<Lint>> {
            BTreeMap::new()
        }
    }
}

#[cfg(not(feature = "plugins"))]
pub use stub::{PluginLinter, PluginRegistry};

#[cfg(all(test, feature = "plugins"))]
mod tests {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use harper_core::linting::FlatConfig;
    use harper_core::spell::MutableDictionary;
    use harper_core::{Document, parsers::PlainEnglish};
    use tower_lsp_server::lsp_types::{HoverContents, MarkupKind, Position};

    use super::*;
    use crate::config::{CodeActionConfig, DiagnosticSeverity};
    use crate::document_state::DocumentState;

    /// Builds the `echo` example plugin and installs it as `harper-xx.wasm` in a fresh directory.
    /// Returns `None` (so the test is skipped) if the wasm target is unavailable, except in CI.
    fn install_echo() -> Option<PathBuf> {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()?
            .to_path_buf();
        let target_dir = root.join("target").join("plugin-fixtures");
        let built = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
            .current_dir(&root)
            .args(["build", "--release", "-p", "harper-plugin-api"])
            .args(["--example", "echo", "--target", "wasm32-unknown-unknown"])
            .arg("--target-dir")
            .arg(&target_dir)
            .status()
            .ok()?
            .success();
        if !built {
            assert!(
                std::env::var_os("CI").is_none(),
                "the echo plugin must build in CI"
            );
            eprintln!("skipping: could not build the echo plugin");
            return None;
        }

        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("harper-ls-plugins-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).ok()?;
        std::fs::copy(
            target_dir.join("wasm32-unknown-unknown/release/examples/echo.wasm"),
            dir.join("harper-xx.wasm"),
        )
        .ok()?;
        Some(dir)
    }

    fn state_with_plugin(dir: &Path, text: &str, words: Vec<String>) -> Option<DocumentState> {
        let registry = PluginRegistry::new();
        let plugin = registry.linter_for("xx", dir, "plain", &FlatConfig::default(), words, &[])?;
        let dict = std::sync::Arc::new(MutableDictionary::new());
        Some(DocumentState {
            document: Document::new(text, &PlainEnglish, &dict),
            plugin: Some(plugin),
            ..Default::default()
        })
    }

    const GERMANISH: &str = "teh cat sat on teh mat and teh dog sat on teh rug today ok";

    #[test]
    fn auto_picks_the_plugin_that_recognizes_the_text() {
        let Some(dir) = install_echo() else { return };
        let registry = PluginRegistry::new();
        let pick = |configured: &str, id: &str, text: &str, previous: Option<&str>| {
            choose_language(
                &registry,
                configured,
                "en",
                plugin_format(id).is_some(),
                text,
                previous.map(str::to_owned),
                &dir,
            )
        };

        // Recognized prose.
        assert_eq!(pick("auto", "markdown", GERMANISH, None), "xx");
        // Prose that no plugin recognizes is English.
        assert_eq!(
            pick(
                "auto",
                "markdown",
                "this is plainly some other text of ten words",
                None
            ),
            "en"
        );
        // Too short to tell: keep what it was.
        assert_eq!(pick("auto", "markdown", "teh cat", Some("xx")), "xx");
        assert_eq!(pick("auto", "markdown", "teh cat", None), "en");
        // Source code is not guessed at.
        assert_eq!(pick("auto", "rust", GERMANISH, None), "en");
        // An explicit choice wins.
        assert_eq!(pick("en", "markdown", GERMANISH, None), "en");
        assert_eq!(pick("xx", "markdown", "hello", None), "xx");
        // A plugin answers to its name, aliases and dialects as well as to its id.
        assert_eq!(pick("Echo", "markdown", "hello", None), "xx");
        assert_eq!(pick("echolalia", "markdown", "hello", None), "xx");
        assert_eq!(pick("Standard", "markdown", "hello", None), "xx");
        assert_eq!(pick("Klingon", "markdown", "hello", None), "Klingon");

        let _ = std::fs::remove_dir_all(dir);
    }

    /// Text too short to tell its language, in a document with no language yet, is checked in
    /// the fallback language; anything that can be told is not.
    #[test]
    fn short_text_is_checked_in_the_fallback_language() {
        let Some(dir) = install_echo() else { return };
        let registry = PluginRegistry::new();
        let pick = |fallback: &str, id: &str, text: &str, previous: Option<&str>| {
            choose_language(
                &registry,
                "auto",
                fallback,
                plugin_format(id).is_some(),
                text,
                previous.map(str::to_owned),
                &dir,
            )
        };

        assert_eq!(pick("xx", "markdown", "teh cat", None), "xx");
        // A name the plugin answers to works as well as its id.
        assert_eq!(pick("Echo", "markdown", "teh cat", None), "xx");
        assert_eq!(pick("en", "markdown", "teh cat", None), "en");
        // The language a document already has is kept.
        assert_eq!(pick("xx", "markdown", "teh cat", Some("en")), "en");
        // Long enough to tell: detection decides, also when it finds no plugin language.
        assert_eq!(
            pick(
                "xx",
                "markdown",
                "this is plainly some other text of more than ten words",
                None
            ),
            "en"
        );
        // Source code stays English.
        assert_eq!(pick("xx", "rust", "teh cat", None), "en");

        let _ = std::fs::remove_dir_all(dir);
    }

    /// The rules of a plugin language are unknown to Harper's own linter, so hover has to ask the
    /// plugin what they are about.
    #[test]
    fn hover_describes_a_plugin_rule() {
        let Some(dir) = install_echo() else { return };
        let mut state = state_with_plugin(&dir, "a teh cat", vec![]).unwrap();
        state.generate_diagnostics(DiagnosticSeverity::Hint);

        let hover = |state: &DocumentState, column| {
            state
                .generate_hover(Position::new(0, column), Some(MarkupKind::Markdown))
                .map(|hover| match hover.contents {
                    HoverContents::Markup(contents) => contents.value,
                    other => panic!("hover should be markup, not {other:?}"),
                })
        };
        let descriptions = state.plugin.as_ref().unwrap().rule_descriptions();
        assert!(!descriptions["Teh"].is_empty());
        assert_eq!(
            hover(&state, 3),
            Some(format!("**Teh**: {}", descriptions["Teh"]))
        );
        assert_eq!(hover(&state, 0), None);

        // An edit makes the published ranges stale.
        state.clear_published();
        assert_eq!(hover(&state, 3), None);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_dialect_is_the_first_name_the_plugin_has() {
        let Some(dir) = install_echo() else { return };
        let registry = PluginRegistry::new();
        let dialect = |names: &[&str]| {
            registry
                .linter_for("xx", &dir, "plain", &FlatConfig::default(), vec![], names)
                .unwrap()
                .dialect()
                .map(str::to_owned)
        };
        assert_eq!(dialect(&[]), None);
        assert_eq!(dialect(&["Klingon", "Standard"]), Some("std".to_owned()));
        assert_eq!(dialect(&["", "xx"]), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A plugin file that is replaced, as `harper-cli plugin install` does with a new version, is
    /// loaded again instead of the old module being kept until a restart.
    #[test]
    fn a_replaced_plugin_file_is_loaded_again() {
        let Some(dir) = install_echo() else { return };
        let path = dir.join("harper-xx.wasm");
        let registry = PluginRegistry::new();
        let load = || {
            registry
                .linter_for("xx", &dir, "plain", &FlatConfig::default(), vec![], &[])
                .is_some()
        };
        assert!(load());

        let bytes = std::fs::read(&path).unwrap();
        let touch = |content: &[u8], secs: u64| {
            std::fs::write(&path, content).unwrap();
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs))
                .unwrap();
        };
        touch(b"not a plugin", 1_000_000);
        assert!(!load(), "the broken file is read");
        touch(&bytes, 2_000_000);
        assert!(load(), "the fixed file is read");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn detect_without_plugins_finds_nothing() {
        let registry = PluginRegistry::new();
        assert_eq!(
            registry.detect(GERMANISH, Path::new("/nonexistent-harper-dir")),
            None
        );
    }

    #[test]
    fn comments_are_linted_as_regions() {
        let Some(dir) = install_echo() else { return };
        let registry = PluginRegistry::new();
        let text = "teh code teh // teh comment\n";
        let plugin = registry
            .linter_for("xx", &dir, "plain", &FlatConfig::default(), vec![], &[])
            .unwrap()
            .with_regions(vec![(14, 27)]);

        let lints = plugin.organized_lints(text);
        let spans: Vec<_> = lints
            .values()
            .flatten()
            .map(|l| (l.span.start, l.span.end))
            .collect();
        assert_eq!(spans, vec![(16, 19)]);

        let none = registry
            .linter_for("xx", &dir, "plain", &FlatConfig::default(), vec![], &[])
            .unwrap()
            .with_regions(vec![]);
        assert!(none.organized_lints(text).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What the English models cost on a document in a plugin language. `cargo test -p harper-ls
    /// --features plugins -- --ignored --nocapture what_the_english_models_cost`
    #[test]
    #[ignore = "a measurement"]
    fn what_the_english_models_cost() {
        use harper_core::parsers::Markdown;
        use std::time::Instant;

        let paragraph = "Das ist ein langer Absatz über die Sprache, die wir hier prüfen, und er \
            hat viele Wörter, damit die Messung etwas zu tun hat. ";
        let text = paragraph.repeat(400);
        let dict = std::sync::Arc::new(MutableDictionary::new());

        let t = Instant::now();
        let english = Document::new(&text, &Markdown::default(), &dict);
        let as_english = t.elapsed();
        let t = Instant::now();
        let other = Document::new(&text, &NotEnglish(Box::new(Markdown::default())), &dict);
        let as_other = t.elapsed();

        eprintln!(
            "{} bytes: {as_english:?} as English, {as_other:?} with NotEnglish",
            text.len()
        );
        assert_eq!(english.get_full_string(), other.get_full_string());
    }

    #[test]
    fn a_plugin_language_document_has_the_same_text_and_spans() {
        use harper_core::parsers::Markdown;

        let text = "Teh cat sat.\n\nTeh dog.";
        let dict = std::sync::Arc::new(MutableDictionary::new());
        let english = Document::new(text, &Markdown::default(), &dict);
        let other = Document::new(text, &NotEnglish(Box::new(Markdown::default())), &dict);
        assert!(!NotEnglish(Box::new(Markdown::default())).is_english());
        assert_eq!(english.get_full_string(), other.get_full_string());
        let spans = |d: &Document| d.get_tokens().iter().map(|t| t.span).collect::<Vec<_>>();
        assert_eq!(spans(&english), spans(&other));
    }

    #[test]
    fn maps_editor_language_ids_to_plugin_formats() {
        assert_eq!(plugin_format("markdown"), Some("markdown"));
        assert_eq!(plugin_format("plaintext"), Some("plain"));
        assert_eq!(plugin_format("rust"), None);
        // Only the text of these is prose; Harper's parser finds it.
        assert_eq!(plugin_format("latex"), None);
        assert_eq!(plugin_format("git-commit"), None);
    }

    #[test]
    fn plugin_lints_become_diagnostics_and_code_actions() {
        let Some(dir) = install_echo() else { return };
        let mut state = state_with_plugin(&dir, "Teh cat sat.", vec![]).unwrap();

        let diagnostics = state.generate_diagnostics(DiagnosticSeverity::Hint);
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].range.start.character, 0);
        assert_eq!(diagnostics[0].range.end.character, 3);

        let actions =
            state.generate_code_actions(diagnostics[0].range, &CodeActionConfig::default());
        assert!(!actions.is_empty());

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn user_words_silence_plugin_lints() {
        let Some(dir) = install_echo() else { return };
        let mut state = state_with_plugin(&dir, "Teh cat.", vec!["Teh".into()]).unwrap();
        assert!(
            state
                .generate_diagnostics(DiagnosticSeverity::Hint)
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// With `"language": "auto"`, new settings used to leave open English documents without a
    /// linter until they were closed.
    #[tokio::test]
    async fn english_documents_are_checked_after_a_settings_change() {
        use serde_json::json;
        use tower_lsp_server::{LanguageServer, LspService, UriExt, lsp_types::*};

        let path = std::env::temp_dir().join(format!("harper-ls-auto-{}.md", std::process::id()));
        std::fs::write(&path, "This is an test.").unwrap();
        let uri = Uri::from_file_path(&path).unwrap();

        let (service, _socket) = LspService::new(|client| {
            crate::backend::Backend::new(client, crate::config::Config::default())
        });
        let server = service.inner();
        let has_actions = async || {
            let params = serde_json::from_value(json!({
                "textDocument": { "uri": uri },
                "range": {
                    "start": { "line": 0, "character": 8 },
                    "end": { "line": 0, "character": 10 },
                },
                "context": { "diagnostics": [] },
            }))
            .unwrap();
            !server
                .code_action(params)
                .await
                .unwrap()
                .unwrap()
                .is_empty()
        };

        server
            .did_open(DidOpenTextDocumentParams {
                text_document: TextDocumentItem::new(
                    uri.clone(),
                    "markdown".to_owned(),
                    1,
                    "This is an test.".to_owned(),
                ),
            })
            .await;
        assert!(has_actions().await);

        server
            .did_change_configuration(DidChangeConfigurationParams {
                settings: json!({ "harper-ls": { "language": "auto" } }),
            })
            .await;
        assert!(has_actions().await);

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn missing_or_mismatched_plugin_gives_no_linter() {
        let dir = std::env::temp_dir().join("harper-ls-no-plugins");
        let registry = PluginRegistry::new();
        assert!(
            registry
                .linter_for("zz", &dir, "plain", &FlatConfig::default(), vec![], &[])
                .is_none()
        );

        let Some(dir) = install_echo() else { return };
        // The file is harper-xx.wasm, but claims to be "xx"; asking for "yy" must not load it.
        std::fs::copy(dir.join("harper-xx.wasm"), dir.join("harper-yy.wasm")).unwrap();
        assert!(
            registry
                .linter_for("yy", &dir, "plain", &FlatConfig::default(), vec![], &[])
                .is_none()
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
