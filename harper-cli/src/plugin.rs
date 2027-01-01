//! Language plugin support for `harper-cli`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use anyhow::Result;
use harper_core::Token;
use harper_core::language_choice::Run;
use harper_core::linting::Lint;
use harper_core::parsers::Parser;
use harper_core::spell::Dictionary;

/// Harper's parser for an input that a language plugin lints, saying that the text is not
/// English. The document then only gives the text and where its prose is, without running the
/// English tagger and chunker ([`Parser::is_english`]); `harper-ls` does the same.
pub struct NotEnglish(pub Box<dyn Parser>);

impl Parser for NotEnglish {
    fn parse(&self, source: &[char]) -> Vec<Token> {
        self.0.parse(source)
    }

    fn is_english(&self) -> bool {
        false
    }
}

/// The format a plugin parses a whole file of this name in, or `None` when it gets only parts of
/// it: the comments of source code, the text of TeX, AsciiDoc, ... (the parts `harper-cli`'s own
/// parser for the file finds; see `FileInput::get_parser`). No name (standard input, text on the
/// command line) and anything unknown is plain text.
pub fn format_for_path(path: Option<&Path>) -> Option<&'static str> {
    let Some(path) = path else {
        return Some("plain");
    };
    match path.extension().and_then(|e| e.to_str()) {
        Some("md" | "markdown" | "mkd" | "mdwn" | "mdown" | "mdtxt" | "mdtext" | "qmd") => {
            Some("markdown")
        }
        Some("org") => Some("org"),
        Some("typ") => Some("typst"),
        Some("txt") => Some("plain"),
        Some(
            "ink" | "lhs" | "tex" | "latex" | "sty" | "cls" | "dtx" | "py" | "pyi" | "adoc"
            | "asciidoc",
        ) => None,
        _ if harper_comments::CommentParser::new_from_filename(
            path,
            harper_core::parsers::MarkdownOptions::default(),
        )
        .is_some() =>
        {
            None
        }
        _ => Some("plain"),
    }
}

/// `harper-cli plugin ...`
#[derive(clap::Subcommand)]
pub enum PluginCommand {
    /// List the plugins in the plugin directory.
    List,
    /// Copy a plugin file into the plugin directory (after checking that it loads).
    Install {
        /// A `harper-<language>.wasm` file.
        file: PathBuf,
    },
    /// Remove the plugin for a language from the plugin directory.
    Remove {
        /// The language id, e.g. `de`.
        language: String,
    },
}

#[cfg(feature = "plugins")]
mod imp {
    use std::sync::{Arc, Mutex};

    use anyhow::{Context, anyhow, bail};
    use harper_core::language_choice::{ENGLISH, languages_of};
    use harper_plugin_api::{LintRequest, PluginConfig, plugin_to_lint};
    use harper_plugin_host::{
        LoadedPlugin, PluginHost, PluginLanguages, default_cache_dir, default_plugin_dir, discover,
        message_language_from_env,
    };

    use super::*;

    /// A loaded language plugin, cheap to clone and share between threads.
    #[derive(Clone)]
    pub struct PluginLinter {
        plugin: Arc<LoadedPlugin>,
        /// The user dictionary. A file's own words are added for that file's request only.
        user_words: Arc<Mutex<Vec<String>>>,
        /// The plugin's id of the dialect to lint in; `None` for its default.
        dialect: Option<String>,
    }

    impl PluginLinter {
        /// `path` wins; otherwise `language` is looked up in the plugin directory.
        /// `None` for both means "built-in English".
        pub fn load(language: Option<&str>, path: Option<&Path>) -> Result<Option<Self>> {
            let path = match (path, language) {
                (Some(p), _) => p.to_path_buf(),
                (None, Some(l)) if l != "en" && l != "auto" => {
                    // A name that cannot be a file name (`Português`) can still be an alias.
                    match plugin_path(l).ok().filter(|exact| exact.exists()) {
                        Some(exact) => exact,
                        // A name, alias or dialect the plugin answers to (`German`, `Swiss`).
                        None => match Self::load_all()?
                            .into_iter()
                            .find(|p| p.plugin.info().answers_to(l))
                        {
                            Some(found) => return Ok(Some(found.in_dialect_named_by(l))),
                            None => bail!(
                                "no language plugin for `{l}` in {}: no harper-{l}.wasm, and no \
                                 plugin there answers to `{l}`",
                                plugin_dir()?.display()
                            ),
                        },
                    }
                }
                _ => return Ok(None),
            };
            let plugin = load_file(&path)?;
            if let Some(l) = language
                && l != "en"
                && l != "auto"
                && !plugin.info().answers_to(l)
            {
                bail!(
                    "{} is a plugin for `{}`, not `{l}`",
                    path.display(),
                    plugin.info().id
                );
            }
            let linter = Self::new(plugin);
            Ok(Some(match language {
                Some(l) => linter.in_dialect_named_by(l),
                None => linter,
            }))
        }

        /// `--language Swiss`, `--language de-CH`: a language named by one of its dialects is
        /// linted in that dialect.
        fn in_dialect_named_by(mut self, name: &str) -> Self {
            self.dialect = self
                .plugin
                .info()
                .dialect_named(name)
                .map(|dialect| dialect.id.clone());
            self
        }

        /// Lint in the dialect `name` (its id, name or an alias), if the plugin has it.
        pub fn knows_dialect(&self, name: &str) -> bool {
            self.plugin.info().dialect_named(name).is_some()
        }

        /// `--dialect Swiss` with a plugin: lint in that dialect. An error when the plugin does
        /// not have it, naming the ones it has.
        pub fn with_dialect(mut self, name: &str) -> Result<Self> {
            let info = self.plugin.info();
            match info.dialect_named(name) {
                Some(dialect) => {
                    self.dialect = Some(dialect.id.clone());
                    Ok(self)
                }
                None => bail!(
                    "the `{}` plugin has no dialect `{name}`; it has: {}",
                    info.id,
                    info.dialects
                        .iter()
                        .map(|d| d.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            }
        }

        /// Every plugin in the plugin directory, for `--language auto`.
        pub fn load_all() -> Result<Vec<Self>> {
            let mut all = Vec::new();
            for path in discover(&plugin_dir()?) {
                match load_file(&path) {
                    Ok(plugin) => all.push(Self::new(plugin)),
                    Err(err) => eprintln!("Warning: skipping {}: {err:#}", path.display()),
                }
            }
            Ok(all)
        }

        fn new(plugin: LoadedPlugin) -> Self {
            Self {
                plugin: Arc::new(plugin),
                user_words: Arc::default(),
                dialect: None,
            }
        }

        /// The language id of the plugin (`de`).
        pub fn id(&self) -> String {
            self.plugin.info().id.clone()
        }

        /// The language `--language auto` assumes for a text too short to tell, as `en` or
        /// the id of one of `plugins`: the one `asked` for, else the system language when a
        /// plugin answers to it, else English.
        pub fn fallback_language(plugins: &[Self], asked: Option<&str>) -> Result<String> {
            let id_of = |name: &str| {
                if name == ENGLISH {
                    return Some(ENGLISH.to_owned());
                }
                plugins
                    .iter()
                    .find(|p| p.plugin.info().answers_to(name))
                    .map(Self::id)
            };
            if let Some(name) = asked {
                return id_of(name).ok_or_else(|| {
                    anyhow!("no language plugin for the fallback language `{name}`")
                });
            }
            // `sk-SK` as a whole (a plugin may answer to it as a dialect), then `sk`.
            Ok(message_language_from_env()
                .and_then(|tag| {
                    id_of(&tag).or_else(|| id_of(tag.split('-').next().unwrap_or_default()))
                })
                .unwrap_or_else(|| ENGLISH.to_owned()))
        }

        /// The stretches of `prose` by language among `plugins` and English, as the rules of
        /// `harper-core` decide them. `fallback` is what [`Self::fallback_language`] returned; `file_words` are the words of this file's dictionaries per language.
        pub fn runs<D: Dictionary>(
            plugins: &[Self],
            prose: &str,
            fallback: &str,
            english: &D,
            file_words: &HashMap<String, Vec<String>>,
        ) -> Vec<Run> {
            let user_words = plugins
                .iter()
                .map(|p| {
                    let id = p.id();
                    let mut words = p
                        .user_words
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();
                    words.extend(file_words.get(&id).into_iter().flatten().cloned());
                    (id, words)
                })
                .collect();
            let mut languages = PluginLanguages {
                plugins: plugins
                    .iter()
                    .map(|p| (p.id(), p.plugin.as_ref()))
                    .collect(),
                english,
                user_words: &user_words,
            };
            languages_of(prose, fallback, None, &mut languages)
        }

        /// Calls `f` with every word in the plugin's dictionary. An error if the plugin cannot
        /// list its words.
        pub fn for_each_word(&self, f: impl FnMut(String)) -> Result<()> {
            if !self.plugin.for_each_word(f)? {
                bail!(
                    "the `{}` plugin ({} {}) cannot list its words; it may be older than this \
                     harper-cli",
                    self.id(),
                    self.plugin.info().name,
                    self.plugin.info().plugin_version
                );
            }
            Ok(())
        }

        pub fn set_user_words(&self, words: Vec<String>) -> Result<()> {
            *self.user_words.lock().unwrap_or_else(|e| e.into_inner()) = words;
            Ok(())
        }

        /// The rule switches `--only` and `--ignore` ask for, in the plugin's own terms: the
        /// plugin's defaults, with everything off first under `--only`. `None` when neither is given.
        /// Rules the plugin does not have are reported, as they would be a typo.
        pub fn rule_config(
            &self,
            only: &Option<Vec<String>>,
            ignore: &Option<Vec<String>>,
        ) -> Result<Option<PluginConfig>> {
            if only.is_none() && ignore.is_none() {
                return Ok(None);
            }
            let mut config = self.plugin.default_config()?;
            for rule in only.iter().chain(ignore.iter()).flatten() {
                if !config.contains_key(rule) {
                    eprintln!(
                        "Warning: the {} plugin has no rule named {rule}.",
                        self.id()
                    );
                }
            }
            if let Some(rules) = only {
                config.values_mut().for_each(|on| *on = Some(false));
                for rule in rules {
                    if let Some(on) = config.get_mut(rule) {
                        *on = Some(true);
                    }
                }
            }
            for rule in ignore.iter().flatten() {
                if let Some(on) = config.get_mut(rule) {
                    *on = Some(false);
                }
            }
            if !config.values().any(|on| *on != Some(false)) {
                eprintln!("Warning: No rules are enabled.");
            }
            Ok(Some(config))
        }

        /// Lints grouped by rule name, like `LintGroup::organized_lints`. With `regions` (the comments
        /// of a source file, the text of a TeX file, ...) only those character ranges are linted.
        /// `file_words` are the file's own dictionary, known for this one request: the files are
        /// linted in parallel, so the words travel with the request.
        pub fn organized_lints(
            &self,
            text: &str,
            format: &str,
            regions: Option<&[(usize, usize)]>,
            file_words: &[String],
            config: Option<PluginConfig>,
        ) -> Result<BTreeMap<String, Vec<Lint>>> {
            let mut words = self
                .user_words
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            words.extend(file_words.iter().cloned());
            self.lint(text, format, regions, words, config)
        }

        fn lint(
            &self,
            text: &str,
            format: &str,
            regions: Option<&[(usize, usize)]>,
            user_words: Vec<String>,
            config: Option<PluginConfig>,
        ) -> Result<BTreeMap<String, Vec<Lint>>> {
            let mut req = LintRequest::plain(text);
            req.format = format.to_owned();
            req.config = config;
            req.user_words = Some(user_words);
            req.dialect = self.dialect.clone();
            req.message_language = message_language_from_env();
            if let Some(regions) = regions {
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

            let mut out = BTreeMap::<String, Vec<Lint>>::new();
            for lint in self.plugin.lint(&req)? {
                out.entry(lint.rule.clone())
                    .or_default()
                    .push(plugin_to_lint(&lint));
            }
            Ok(out)
        }
    }

    fn plugin_dir() -> Result<PathBuf> {
        default_plugin_dir().ok_or_else(|| anyhow!("could not determine the config directory"))
    }

    /// `<plugin directory>/harper-<language>.wasm`. `language` names a file there, so it may only
    /// hold letters, digits, `-` and `_`: `remove ../x` must not reach outside the directory.
    fn plugin_path(language: &str) -> Result<PathBuf> {
        if language.is_empty()
            || !language
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            bail!("`{language}` is not a language id (letters, digits, `-` and `_`)");
        }
        Ok(plugin_dir()?.join(format!("harper-{language}.wasm")))
    }

    /// Loads the plugin, keeping its compiled module in the cache that `harper-ls` uses: compiling
    /// a large module takes seconds, reading it back milliseconds.
    fn load_file(path: &Path) -> Result<LoadedPlugin> {
        let host = PluginHost::new()?;
        match default_cache_dir() {
            Some(cache) => host.load_file_cached(path, cache),
            None => host.load_file(path),
        }
        .with_context(|| format!("could not load plugin {}", path.display()))
    }

    pub fn run(command: PluginCommand) -> Result<()> {
        let dir = plugin_dir()?;
        match command {
            PluginCommand::List => {
                println!("Plugin directory: {}", dir.display());
                for path in discover(&dir) {
                    match load_file(&path) {
                        Ok(p) => {
                            let i = p.info();
                            println!(
                                "{}\t{} ({})\tv{}\t{}",
                                i.id,
                                i.name,
                                path.file_name().unwrap_or_default().to_string_lossy(),
                                i.plugin_version,
                                if i.dialects.is_empty() {
                                    String::new()
                                } else {
                                    format!(
                                        "dialects: {}",
                                        i.dialects
                                            .iter()
                                            .map(|d| d.id.as_str())
                                            .collect::<Vec<_>>()
                                            .join(", ")
                                    )
                                }
                            );
                        }
                        Err(e) => println!("{}\tinvalid: {e:#}", path.display()),
                    }
                }
            }
            PluginCommand::Install { file } => {
                let plugin = load_file(&file)?;
                let id = &plugin.info().id;
                let target = plugin_path(id)
                    .with_context(|| format!("the plugin has an unusable language id `{id}`"))?;
                std::fs::create_dir_all(&dir)?;
                std::fs::copy(&file, &target)?;
                println!(
                    "Installed `{id}` ({}) to {}",
                    plugin.info().name,
                    target.display()
                );
            }
            PluginCommand::Remove { language } => {
                let target = plugin_path(&language)?;
                std::fs::remove_file(&target).with_context(|| {
                    format!("no plugin for `{language}` at {}", target.display())
                })?;
                println!("Removed {}", target.display());
            }
        }
        Ok(())
    }
}

#[cfg(feature = "plugins")]
pub use harper_plugin_host::prose_of;
#[cfg(feature = "plugins")]
pub use imp::{PluginLinter, run};

#[cfg(not(feature = "plugins"))]
mod stub {
    use super::*;

    #[derive(Clone)]
    pub struct PluginLinter;

    impl PluginLinter {
        pub fn load(language: Option<&str>, path: Option<&Path>) -> Result<Option<Self>> {
            if path.is_some() || language.is_some_and(|l| l != "en" && l != "auto") {
                anyhow::bail!("this build of harper-cli does not support language plugins");
            }
            Ok(None)
        }

        pub fn load_all() -> Result<Vec<Self>> {
            Ok(Vec::new())
        }

        pub fn id(&self) -> String {
            String::new()
        }

        pub fn fallback_language(_plugins: &[Self], _asked: Option<&str>) -> Result<String> {
            Ok("en".to_owned())
        }

        pub fn runs<D: Dictionary>(
            _plugins: &[Self],
            _prose: &str,
            _fallback: &str,
            _english: &D,
            _file_words: &HashMap<String, Vec<String>>,
        ) -> Vec<Run> {
            Vec::new()
        }

        pub fn set_user_words(&self, _words: Vec<String>) -> Result<()> {
            Ok(())
        }

        pub fn for_each_word(&self, _f: impl FnMut(String)) -> Result<()> {
            Ok(())
        }

        pub fn knows_dialect(&self, _name: &str) -> bool {
            false
        }

        pub fn with_dialect(self, _name: &str) -> Result<Self> {
            Ok(self)
        }

        pub fn organized_lints(
            &self,
            _text: &str,
            _format: &str,
            _regions: Option<&[(usize, usize)]>,
            _file_words: &[String],
            _config: Option<()>,
        ) -> Result<BTreeMap<String, Vec<Lint>>> {
            Ok(BTreeMap::new())
        }

        pub fn rule_config(
            &self,
            _only: &Option<Vec<String>>,
            _ignore: &Option<Vec<String>>,
        ) -> Result<Option<()>> {
            Ok(None)
        }
    }

    pub fn run(_command: PluginCommand) -> Result<()> {
        anyhow::bail!("this build of harper-cli does not support language plugins")
    }
}

#[cfg(not(feature = "plugins"))]
pub use stub::{PluginLinter, run};

/// Without plugins nothing but English can be told apart, so the text is as good as it is.
#[cfg(not(feature = "plugins"))]
pub fn prose_of(source: &[char], _tokens: &[harper_core::Token]) -> String {
    source.iter().collect()
}
