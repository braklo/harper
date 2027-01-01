//! Connects `harper-ls` to language plugins (WebAssembly modules, see `harper-plugin-api`). All
//! `plugins` feature handling lives in this file; the rest of `harper-ls` only sees
//! [`PluginRegistry`] and [`PluginLinter`].

use std::collections::{BTreeMap, HashMap};

use harper_core::Token;
use harper_core::language_choice::Run;
use harper_core::linting::Lint;
use harper_core::parsers::Parser;
use harper_core::spell::Dictionary;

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

/// What the language rules of `harper-core` decide from, besides the text.
#[cfg_attr(not(feature = "plugins"), allow(dead_code))]
pub struct AutoInput<'a, D: Dictionary> {
    /// The language to assume for a text too short to tell, as configured.
    pub fallback: &'a str,
    /// The language the document had before.
    pub previous: Option<String>,
    /// The dictionary English text is checked with.
    pub english: &'a D,
    /// The user's own words per plugin language.
    pub user_words: &'a HashMap<String, Vec<String>>,
    pub plugin_dir: &'a std::path::Path,
}

/// The language a document is configured to be in, under the id its plugin has.
pub fn configured_language(
    plugins: &PluginRegistry,
    configured: &str,
    plugin_dir: &std::path::Path,
) -> String {
    if configured == "en" {
        return "en".to_owned();
    }
    plugins
        .resolve(configured, plugin_dir)
        .unwrap_or_else(|| configured.to_owned())
}

/// The language most of a text is in. A text without a sentence keeps the language it had,
/// else takes the one to assume.
pub fn main_language(runs: &[Run], previous: Option<&str>, fallback: &str) -> String {
    let mut lengths = BTreeMap::<&str, usize>::new();
    for run in runs {
        *lengths.entry(run.language.as_str()).or_default() += run.end - run.start;
    }
    lengths
        .into_iter()
        .max_by_key(|(_, length)| *length)
        .map(|(language, _)| language)
        .or(previous)
        .unwrap_or(fallback)
        .to_owned()
}

/// Keeps the lints that start in a stretch of `language`.
pub fn keep_language(lints: &mut BTreeMap<String, Vec<Lint>>, runs: &[Run], language: &str) {
    for list in lints.values_mut() {
        list.retain(|lint| {
            runs.iter().any(|run| {
                run.language == language
                    && run.start <= lint.span.start
                    && lint.span.start < run.end
            })
        });
    }
}

#[cfg(feature = "plugins")]
mod imp {
    use std::collections::{BTreeMap, HashMap};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::SystemTime;

    use harper_core::language_choice::{ENGLISH, Run, languages_of};
    use harper_core::linting::{FlatConfig, Lint};
    use harper_core::spell::Dictionary;
    use harper_plugin_api::{LintRequest, PluginConfig, plugin_to_lint};
    use harper_plugin_host::{LoadedPlugin, PluginHost, PluginLanguages};
    use tracing::{error, warn};

    use super::{AutoInput, configured_language};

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

        /// Every plugin in `dir` by language id. Loads them (once; they are kept), but none
        /// builds its dictionary until asked about words.
        fn installed(&self, dir: &Path) -> Vec<(String, Arc<LoadedPlugin>)> {
            harper_plugin_host::discover(dir)
                .into_iter()
                .filter_map(|path| {
                    let id = path
                        .file_stem()?
                        .to_str()?
                        .strip_prefix("harper-")?
                        .to_owned();
                    let plugin = self.load(&id, dir)?;
                    Some((id, plugin))
                })
                .collect()
        }

        /// The stretches of `text` by language, as the rules of `harper-core` decide them.
        pub fn runs<D: Dictionary>(&self, text: &str, input: AutoInput<D>) -> Vec<Run> {
            let installed = self.installed(input.plugin_dir);
            let fallback = configured_language(self, input.fallback, input.plugin_dir);
            let mut languages = PluginLanguages {
                plugins: installed
                    .iter()
                    .map(|(id, plugin)| (id.clone(), plugin.as_ref()))
                    .collect(),
                english: input.english,
                user_words: input.user_words,
            };
            languages_of(text, &fallback, input.previous.as_deref(), &mut languages)
        }

        /// Like [`Self::runs`], but only English and the language to assume are asked, so that no
        /// other plugin has to be loaded. A further language can only explain more of the text:
        /// what is explained here stays explained.
        pub fn runs_without_others<D: Dictionary>(
            &self,
            text: &str,
            input: &AutoInput<D>,
        ) -> Vec<Run> {
            let fallback = configured_language(self, input.fallback, input.plugin_dir);
            let plugin = (fallback != ENGLISH)
                .then(|| self.load(&fallback, input.plugin_dir))
                .flatten();
            let mut languages = PluginLanguages {
                plugins: plugin
                    .iter()
                    .map(|plugin| (fallback.clone(), plugin.as_ref()))
                    .collect(),
                english: input.english,
                user_words: input.user_words,
            };
            languages_of(text, &fallback, input.previous.as_deref(), &mut languages)
        }

        /// The ids of the installed plugins.
        pub fn ids(&self, dir: &Path) -> Vec<String> {
            self.installed(dir).into_iter().map(|(id, _)| id).collect()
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
            let set = serde_json::to_value(config)
                .and_then(serde_json::from_value::<PluginConfig>)
                .unwrap_or_default();
            // A plugin keeps what it was last told, so every request names all of its rules:
            // one whose setting was removed is back at its default.
            let mut config = plugin.default_config().unwrap_or_default();
            config.extend(set.into_iter().filter(|(_, enabled)| enabled.is_some()));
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

        /// The rules the plugin is told about.
        #[cfg(test)]
        pub fn config(&self) -> &PluginConfig {
            &self.config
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
pub use harper_plugin_host::prose_of;
#[cfg(feature = "plugins")]
pub use imp::{PluginLinter, PluginRegistry};

/// Stand-ins so that the rest of the crate compiles without the `plugins` feature.
/// A language other than English then simply has no linter.
#[cfg(not(feature = "plugins"))]
mod stub {
    use std::collections::BTreeMap;
    use std::path::Path;

    use harper_core::language_choice::Run;
    use harper_core::linting::{FlatConfig, Lint};
    use harper_core::spell::Dictionary;

    use super::AutoInput;

    pub struct PluginRegistry;

    impl PluginRegistry {
        pub fn new() -> Self {
            Self
        }

        pub fn retry_failed(&self) {}

        pub fn runs<D: Dictionary>(&self, _text: &str, _input: AutoInput<D>) -> Vec<Run> {
            Vec::new()
        }

        pub fn runs_without_others<D: Dictionary>(
            &self,
            _text: &str,
            _input: &AutoInput<D>,
        ) -> Vec<Run> {
            Vec::new()
        }

        pub fn ids(&self, _dir: &Path) -> Vec<String> {
            Vec::new()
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

/// Without plugins nothing but English can be told apart, so the text is as good as it is.
#[cfg(not(feature = "plugins"))]
pub fn prose_of(source: &[char], _tokens: &[Token]) -> String {
    source.iter().collect()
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
    use crate::document_state::{DocumentState, Mixed};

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

    /// The language `update_document` would settle on for a document.
    fn choose_language(
        registry: &PluginRegistry,
        configured: &str,
        fallback: &str,
        is_prose: bool,
        text: &str,
        previous: Option<String>,
        dir: &Path,
    ) -> String {
        if configured != "auto" {
            return configured_language(registry, configured, dir);
        }
        if !is_prose {
            return previous.unwrap_or_else(|| "en".to_owned());
        }
        let runs = registry.runs(
            text,
            AutoInput {
                fallback,
                previous: previous.clone(),
                english: harper_core::spell::FstDictionary::curated().as_ref(),
                user_words: &Default::default(),
                plugin_dir: dir,
            },
        );
        main_language(
            &runs,
            previous.as_deref(),
            &configured_language(registry, fallback, dir),
        )
    }

    /// Echo misses each "teh", more than half of the words, and English all of them.
    const UNKNOWN_TO_ECHO: &str = "Teh vrk teh zbl teh grk teh.";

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
        // Short text that a plugin recognizes is its language.
        assert_eq!(pick("auto", "markdown", "teh cat", None), "xx");
        // Nothing to go by: the language to assume.
        assert_eq!(pick("auto", "markdown", "a cat", None), "en");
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
        assert_eq!(pick("en", "markdown", "a cat", None), "en");
        // A short text a plugin recognizes is its language, whatever the document had.
        assert_eq!(pick("xx", "markdown", "teh cat", Some("en")), "xx");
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

    /// A document in several languages has its plugins in `mixed`; the hint on text no language
    /// explains is no rule and has nothing to describe.
    #[test]
    fn hover_describes_a_plugin_rule_in_a_mixed_document() {
        let Some(dir) = install_echo() else { return };
        let mut state = state_with_plugin(&dir, "a teh cat\n\nqui est la", vec![]).unwrap();
        let plugin = state.plugin.take().unwrap();
        let descriptions = plugin.rule_descriptions();
        state.mixed = Some(Mixed {
            runs: vec![Run {
                start: 0,
                end: 21,
                language: "xx".to_owned(),
                unexplained: false,
            }],
            plugins: vec![("xx".to_owned(), plugin)],
        });
        state.unexplained = vec![(11, 21)];
        assert_eq!(
            state.generate_diagnostics(DiagnosticSeverity::Error).len(),
            2
        );

        let hover = |line, column| {
            state
                .generate_hover(Position::new(line, column), Some(MarkupKind::PlainText))
                .map(|hover| match hover.contents {
                    HoverContents::Markup(contents) => contents.value,
                    other => panic!("hover should be markup, not {other:?}"),
                })
        };
        assert_eq!(hover(0, 3), Some(format!("Teh: {}", descriptions["Teh"])));
        assert_eq!(hover(2, 1), None);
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

    /// A plugin keeps the rules it was told about, so a rule the settings no longer name has
    /// to be sent at its default.
    #[test]
    fn every_rule_of_the_plugin_is_sent_to_it() {
        let Some(dir) = install_echo() else { return };
        let registry = PluginRegistry::new();
        let sent = |settings: &FlatConfig| {
            let linter = registry
                .linter_for("xx", &dir, "plain", settings, vec![], &[])
                .unwrap();
            let rule = |name: &str| linter.config().get(name).copied().flatten();
            (rule("Teh"), rule("Repeat"), rule("Shout"))
        };
        let defaults = (Some(true), Some(true), Some(false));
        assert_eq!(sent(&FlatConfig::default()), defaults);

        let mut settings = FlatConfig::default();
        settings.set_rule_enabled("Teh", false);
        settings.set_rule_enabled("Shout", true);
        assert_eq!(sent(&settings), (Some(false), Some(true), Some(true)));

        settings.unset_rule_enabled("Teh");
        settings.unset_rule_enabled("Shout");
        assert_eq!(sent(&settings), defaults);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Text in a language that is not installed gets one hint instead of a lint per word.
    #[test]
    fn a_language_that_is_not_installed_gets_one_hint() {
        let registry = PluginRegistry::new();
        let dict = harper_core::spell::FstDictionary::curated();
        let french = "Nous avons regardé les fenêtres de cette maison hier soir.";
        let text = format!("This is an ordinary English sentence.\n\n{french}");
        let spans: Vec<_> = registry
            .runs_without_others(
                &text,
                &AutoInput {
                    fallback: "en",
                    previous: None,
                    english: &dict,
                    user_words: &Default::default(),
                    plugin_dir: Path::new("no-plugins"),
                },
            )
            .into_iter()
            .filter(|run| run.unexplained)
            .map(|run| (run.start, run.end))
            .collect();
        assert_eq!(spans.len(), 1, "{spans:?}");

        let mut state = DocumentState {
            document: Document::new(&text, &PlainEnglish, &dict),
            linter: harper_core::linting::LintGroup::new_curated(
                dict.clone(),
                harper_core::Dialect::American,
            ),
            unexplained: spans,
            ..Default::default()
        };
        let diagnostics = state.generate_diagnostics(DiagnosticSeverity::Error);
        assert_eq!(diagnostics.len(), 1, "{diagnostics:#?}");
        assert_eq!(
            diagnostics[0].severity,
            Some(tower_lsp_server::lsp_types::DiagnosticSeverity::HINT)
        );
        assert_eq!(diagnostics[0].range.start.line, 2);
    }

    /// The plugin of the set language is asked along with English: text it knows is not in a
    /// language that is not installed.
    #[test]
    fn the_plugin_of_the_set_language_explains_text() {
        let Some(dir) = install_echo() else { return };
        let registry = PluginRegistry::new();
        let dict = harper_core::spell::FstDictionary::curated();
        let unexplained = |fallback: &str, text: &str| {
            registry
                .runs_without_others(
                    text,
                    &AutoInput {
                        fallback,
                        previous: None,
                        english: &dict,
                        user_words: &Default::default(),
                        plugin_dir: &dir,
                    },
                )
                .iter()
                .any(|run| run.unexplained)
        };

        // Echo knows every word but "teh".
        let french = "Nous avons regardé les fenêtres de cette maison hier soir.";
        assert!(unexplained("en", french));
        assert!(!unexplained("xx", french));
        assert!(unexplained("xx", UNKNOWN_TO_ECHO));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The line and code of each diagnostic `harper-ls` publishes for a Markdown document, and
    /// what it then answers about the document's languages. The server runs as for an editor,
    /// because it asks its client for the settings.
    async fn published(
        settings: serde_json::Value,
        text: &str,
    ) -> (Vec<(u64, String)>, serde_json::Value) {
        use serde_json::{Value, json};
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, duplex, split};
        use tower_lsp_server::{LspService, Server};

        let (editor, server) = duplex(1 << 16);
        let (read, write) = split(server);
        let (service, socket) = LspService::new(|client| {
            crate::backend::Backend::new(client, crate::config::Config::default())
        });
        tokio::spawn(Server::new(read, write, socket).serve(service));

        let mut diagnostics = Vec::new();
        let (from_server, mut to_server) = split(editor);
        let mut from_server = BufReader::new(from_server);
        let framed = |mut message: Value| {
            message["jsonrpc"] = "2.0".into();
            let body = message.to_string();
            format!("Content-Length: {}\r\n\r\n{body}", body.len())
        };
        let initialize = framed(json!({
            "id": 1, "method": "initialize", "params": { "capabilities": {} },
        }));
        to_server.write_all(initialize.as_bytes()).await.unwrap();

        loop {
            let mut length = 0;
            loop {
                let mut line = String::new();
                from_server.read_line(&mut line).await.unwrap();
                if let Some(value) = line.strip_prefix("Content-Length: ") {
                    length = value.trim().parse().unwrap();
                } else if line.trim().is_empty() {
                    break;
                }
            }
            let mut body = vec![0; length];
            from_server.read_exact(&mut body).await.unwrap();
            let message: Value = serde_json::from_slice(&body).unwrap();

            let answers = match message["method"].as_str() {
                Some("textDocument/publishDiagnostics") => {
                    diagnostics = message["params"]["diagnostics"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|d| {
                            let line = d["range"]["start"]["line"].as_u64().unwrap();
                            (line, d["code"].as_str().unwrap_or_default().to_owned())
                        })
                        .collect();
                    let params = json!({
                        "command": "HarperDocumentLanguages",
                        "arguments": ["untitled:note"],
                    });
                    vec![json!({ "id": 2, "method": "workspace/executeCommand", "params": params })]
                }
                None if message["id"] == 2 => return (diagnostics, message["result"].clone()),
                Some("workspace/configuration") => {
                    vec![json!({ "id": message["id"], "result": [{ "harper-ls": settings }] })]
                }
                Some(_) if !message["id"].is_null() => {
                    vec![json!({ "id": message["id"], "result": null })]
                }
                None if message["id"] == 1 => vec![
                    json!({ "method": "initialized", "params": {} }),
                    json!({ "method": "textDocument/didOpen", "params": { "textDocument": {
                        "uri": "untitled:note", "languageId": "markdown", "version": 1,
                        "text": text,
                    } } }),
                ],
                _ => Vec::new(),
            };
            for answer in answers {
                to_server
                    .write_all(framed(answer).as_bytes())
                    .await
                    .unwrap();
            }
        }
    }

    /// With a plugin language set, a paragraph that neither it nor English explains gets one
    /// hint, and the rest of the document its lints.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_set_plugin_language_does_not_lint_unexplained_text() {
        let Some(dir) = install_echo() else { return };
        let text = format!("The dog and teh cat sat here.\n\n{UNKNOWN_TO_ECHO}\n");
        let settings = serde_json::json!({
            "language": "xx",
            "pluginDirectory": dir,
            "userDictPath": dir.join("dictionary.txt"),
        });
        let (diagnostics, languages) = tokio::time::timeout(
            std::time::Duration::from_secs(120),
            published(settings, &text),
        )
        .await
        .expect("diagnostics are published");
        assert_eq!(
            diagnostics,
            [(0, "Teh".to_owned()), (2, "UnexplainedLanguage".to_owned())]
        );
        let position = |line: u32| serde_json::json!({ "line": line, "character": 0 });
        assert_eq!(
            languages,
            serde_json::json!([
                { "language": "xx", "range": { "start": position(0), "end": position(2) } },
                { "language": null, "range": { "start": position(2), "end": position(3) } },
            ])
        );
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

    /// A document in two languages: each linter reads all of it and keeps what it says about
    /// its own stretches.
    #[test]
    fn each_language_keeps_the_lints_of_its_own_stretches() {
        let Some(dir) = install_echo() else { return };
        let registry = PluginRegistry::new();
        let text =
            "This is teh first sentence of the English paragraph in this note.\n\nteh teh dog";
        let split = text.find("teh teh").unwrap();
        let run = |start, end, language: &str| Run {
            start,
            end,
            unexplained: false,
            language: language.to_owned(),
        };
        let runs = [run(0, split, "en"), run(split, text.len(), "xx")];
        let mut lints = registry
            .linter_for("xx", &dir, "plain", &FlatConfig::default(), vec![], &[])
            .unwrap()
            .organized_lints(text);
        keep_language(&mut lints, &runs, "xx");

        assert!(lints.values().flatten().count() > 0);
        assert!(lints.values().flatten().all(|l| l.span.start >= split));
        assert_eq!(main_language(&runs, None, "en"), "en");
        assert_eq!(main_language(&[], Some("xx"), "en"), "xx");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn detect_without_plugins_finds_nothing() {
        let registry = PluginRegistry::new();
        assert!(
            registry
                .ids(Path::new("/nonexistent-harper-dir"))
                .is_empty()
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
