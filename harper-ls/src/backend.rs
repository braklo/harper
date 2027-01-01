use std::collections::{BTreeSet, HashMap};
use std::fs::OpenOptions;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::config::Config;
use crate::document_state::{DocumentState, Mixed};
use crate::ignored_lints_io::{load_ignored_lints, save_ignored_lints};
use crate::io_utils::fileify_path;
use crate::plugins::{
    AutoInput, NotEnglish, PluginRegistry, configured_language as language_id_of, main_language,
    plugin_format, prose_of,
};
use anyhow::{Context, Result, anyhow};
use futures::future::join;
use harper_asciidoc::AsciidocParser;
use harper_comments::{CommentParser, comment_regions};
use harper_core::language_choice::Run;
use harper_core::linting::{FlatConfig, LintGroup};
use harper_core::parsers::{
    CollapseIdentifiers, IsolateEnglish, Markdown, MarkdownOptions, OrgMode, Parser, PlainEnglish,
};
use harper_core::spell::{Dictionary, FstDictionary, MergedDictionary, MutableDictionary};
use harper_core::{Dialect, DictWordMetadata, Document, IgnoredLints};
use harper_dictionary_wordlist::{load_dict, save_dict};
use harper_git_commit::GitCommitParser;
use harper_html::HtmlParser;
use harper_ink::InkParser;
use harper_jjdescription::JJDescriptionParser;
use harper_literate_haskell::LiterateHaskellParser;
use harper_python::PythonParser;
use harper_stats::{Record, Stats};
use harper_tex::TeX;
use harper_typst::Typst;
use serde_json::{Value, json};
use tokio::sync::{Mutex, RwLock};
use tower_lsp_server::jsonrpc::Result as JsonResult;
use tower_lsp_server::lsp_types::notification::PublishDiagnostics;
use tower_lsp_server::lsp_types::{
    CodeActionOrCommand, CodeActionParams, CodeActionProviderCapability, CodeActionResponse,
    ConfigurationItem, Diagnostic, DidChangeConfigurationParams, DidChangeTextDocumentParams,
    DidChangeWatchedFilesParams, DidChangeWatchedFilesRegistrationOptions,
    DidCloseTextDocumentParams, DidOpenTextDocumentParams, ExecuteCommandOptions,
    ExecuteCommandParams, FileChangeType, FileSystemWatcher, GlobPattern, Hover, HoverParams,
    HoverProviderCapability, InitializeParams, InitializeResult, InitializedParams, MarkupKind,
    MessageType, PublishDiagnosticsParams, Range, Registration, ServerCapabilities, ServerInfo,
    TextDocumentSyncCapability, TextDocumentSyncKind, TextDocumentSyncOptions,
    TextDocumentSyncSaveOptions, Uri, WatchKind,
};
use tower_lsp_server::{Client, LanguageServer, UriExt};
use tracing::{error, info, warn};

/// Return harper-ls version
pub fn ls_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[derive(Clone)]
pub struct Backend {
    client: Client,
    root: Arc<RwLock<PathBuf>>,
    config: Arc<RwLock<Config>>,
    stats: Arc<RwLock<Stats>>,
    plugins: Arc<PluginRegistry>,
    doc_state: Arc<Mutex<HashMap<Uri, DocumentState>>>,
    /// The client's first supported hover format. `None` when it advertised none, and hover
    /// then answers with a plain string, the shape older clients expect.
    hover_kind: Arc<RwLock<Option<MarkupKind>>>,
    pending_diagnostic_tasks: Arc<Mutex<HashMap<Uri, tokio::task::JoinHandle<()>>>>,
}

/// Harper's parser for a document whose prose is only part of the text: the comments of source
/// code, the text of TeX, HTML, AsciiDoc, a commit message, ... For a plugin language, the parts
/// it finds are what the plugin checks.
fn region_parser(language_id: &str, markdown_options: MarkdownOptions) -> Option<Box<dyn Parser>> {
    if let Some(parser) = CommentParser::new_from_language_id(language_id, markdown_options) {
        return Some(Box::new(parser));
    }
    match language_id {
        "git-commit" | "gitcommit" | "octo" | "scminput" => {
            Some(Box::new(GitCommitParser::default()))
        }
        "html" => Some(Box::new(HtmlParser::default())),
        "asciidoc" => Some(Box::new(AsciidocParser::default())),
        "ink" => Some(Box::new(InkParser::default())),
        "jj-commit" | "jjdescription" => Some(Box::new(JJDescriptionParser::new(markdown_options))),
        "lhaskell" | "literate haskell" => Some(Box::new(LiterateHaskellParser::new_markdown(
            markdown_options,
        ))),
        "python" => Some(Box::new(PythonParser::default())),
        "tex" | "plaintex" | "latex" => Some(Box::new(TeX::default())),
        _ => None,
    }
}

impl Backend {
    pub fn new(client: Client, config: Config) -> Self {
        Self {
            client,
            root: Arc::new(RwLock::new(".".into())),
            stats: Arc::new(RwLock::new(Stats::new())),
            plugins: Arc::new(PluginRegistry::new()),
            config: Arc::new(RwLock::new(config)),
            doc_state: Arc::new(Mutex::new(HashMap::new())),
            hover_kind: Arc::new(RwLock::new(None)),
            pending_diagnostic_tasks: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Where earlier versions kept the dictionary of a language: English kept `base`, any other
    /// language got its id before the extension (`dictionary.txt` became `dictionary-de.txt`) or,
    /// for a directory-like path, at the end.
    fn language_path(base: &Path, language: &str) -> PathBuf {
        if language == "en" {
            return base.to_path_buf();
        }
        let suffix = format!("-{language}");
        match base.extension() {
            Some(ext) => {
                let stem = base.file_stem().unwrap_or_default().to_string_lossy();
                base.with_file_name(format!("{stem}{suffix}.{}", ext.to_string_lossy()))
            }
            None => {
                let name = base.file_name().unwrap_or_default().to_string_lossy();
                base.with_file_name(format!("{name}{suffix}"))
            }
        }
    }

    /// The language a document is being checked in.
    async fn document_language(&self, uri: &Uri) -> String {
        let docs = self.doc_state.lock().await;
        docs.get(uri)
            .and_then(|doc| doc.language.clone())
            .unwrap_or_else(|| "en".to_owned())
    }

    /// Load a specific file's dictionary
    async fn load_file_dictionary(
        &self,
        uri: &Uri,
        language: &str,
    ) -> anyhow::Result<MutableDictionary> {
        // VS Code's unsaved documents have "untitled" scheme
        if uri
            .scheme()
            .is_some_and(|scheme| scheme.eq_lowercase("untitled"))
        {
            return Ok(MutableDictionary::new());
        }

        let path = self
            .get_file_dict_path(uri, language)
            .await
            .context("Unable to get the file path.")?;

        load_dict(path, self.config.read().await.dialect)
            .await
            .map_err(|err| info!("{err}"))
            .or(Ok(MutableDictionary::new()))
    }

    /// Compute the location of the ignored lint's store.
    async fn get_ignored_lints_path(&self, uri: &Uri) -> anyhow::Result<PathBuf> {
        let config = self.config.read().await;

        Ok(config.ignored_lints_path.join(fileify_path(uri)?))
    }

    async fn save_ignored_lints(&self, uri: &Uri, ignored_lints: &IgnoredLints) -> Result<()> {
        save_ignored_lints(
            self.get_ignored_lints_path(uri)
                .await
                .context("Unable to get ignored lints path.")?,
            ignored_lints,
        )
        .await
        .context("Unable to save ignored lints to path.")
    }

    async fn load_ignored_lints(&self, uri: &Uri) -> Result<IgnoredLints> {
        // VS Code's unsaved documents have "untitled" scheme
        if uri
            .scheme()
            .is_some_and(|scheme| scheme.eq_lowercase("untitled"))
        {
            return Ok(IgnoredLints::new());
        }

        Ok(load_ignored_lints(
            self.get_ignored_lints_path(uri)
                .await
                .context("Unable to get ignored lints path.")?,
        )
        .await
        .map_err(|err| info!("{err}"))
        .unwrap_or(IgnoredLints::new()))
    }

    /// Compute the location of the file's specific dictionary
    async fn get_file_dict_path(&self, uri: &Uri, language: &str) -> anyhow::Result<PathBuf> {
        let config = self.config.read().await;

        // Another language's file dictionaries live in a directory of their own,
        // `file_dictionaries-de` beside `file_dictionaries`.
        let dir = &config.file_dict_path;
        let dir = if language == "en" {
            dir.clone()
        } else {
            let name = dir.file_name().unwrap_or_default().to_string_lossy();
            dir.with_file_name(format!("{name}-{language}"))
        };
        Ok(dir.join(fileify_path(uri)?))
    }

    async fn save_file_dictionary(
        &self,
        uri: &Uri,
        language: &str,
        dict: impl Dictionary,
    ) -> Result<()> {
        save_dict(
            self.get_file_dict_path(uri, language)
                .await
                .context("Unable to get the file path.")?,
            dict,
        )
        .await
        .context("Unable to save the dictionary to path.")
    }

    /// The user and workspace dictionaries are shared by all languages: names, terms and
    /// abbreviations are right in every one of them. Earlier versions kept a file for each
    /// language (see [`Self::language_path`]); its words are moved into the shared file and the
    /// file is removed, so nothing added before is lost.
    async fn merge_language_dictionary(shared: &Path, language: &str, dialect: Dialect) {
        let old = Self::language_path(shared, language);
        if old == shared {
            return;
        }
        let Ok(old_dict) = load_dict(&old, dialect).await else {
            return;
        };

        let mut dict = load_dict(shared, dialect)
            .await
            .unwrap_or(MutableDictionary::new());
        for word in old_dict.words_iter() {
            dict.append_word(word, DictWordMetadata::default());
        }

        match save_dict(shared, dict).await {
            Ok(()) => {
                if let Err(err) = tokio::fs::remove_file(&old).await {
                    error!("Unable to remove {}: {err}", old.display());
                }
            }
            Err(err) => error!(
                "Unable to merge {} into {}: {err}",
                old.display(),
                shared.display()
            ),
        }
    }

    async fn load_user_dictionary(&self, language: &str) -> MutableDictionary {
        let config = self.config.read().await;
        Self::merge_language_dictionary(&config.user_dict_path, language, config.dialect).await;

        load_dict(&config.user_dict_path, config.dialect)
            .await
            .map_err(|err| info!("{err}"))
            .unwrap_or(MutableDictionary::new())
    }

    async fn save_user_dictionary(&self, dict: impl Dictionary) -> Result<()> {
        let config = self.config.read().await;

        save_dict(&config.user_dict_path, dict)
            .await
            .map_err(|err| anyhow!("Unable to save the dictionary to file: {err}"))
    }

    async fn load_workspace_dictionary(&self, language: &str) -> MutableDictionary {
        let config = self.config.read().await;
        Self::merge_language_dictionary(&config.workspace_dict_path, language, config.dialect)
            .await;

        load_dict(&config.workspace_dict_path, config.dialect)
            .await
            .map_err(|err| info!("{err}"))
            .unwrap_or(MutableDictionary::new())
    }

    async fn save_workspace_dictionary(&self, dict: impl Dictionary) -> Result<()> {
        let config = self.config.read().await;
        save_dict(&config.workspace_dict_path, dict)
            .await
            .map_err(|err| anyhow!("Unable to save the dictionary to file: {err}"))
    }

    async fn save_stats(&self) -> Result<()> {
        let (config, stats) = join(self.config.read(), self.stats.read()).await;

        if let Some(parent) = config.stats_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        let mut writer = BufWriter::new(
            OpenOptions::new()
                .read(true)
                .append(true)
                .create(true)
                .open(&config.stats_path)?,
        );
        stats.write(&mut writer)?;
        writer.flush()?;

        Ok(())
    }

    /// The stretches of a document by language, for `language: auto`. `None` when the document
    /// holds no prose that could say: a file of a kind only English is checked in.
    #[allow(clippy::too_many_arguments)]
    async fn language_runs(
        &self,
        uri: &Uri,
        text: &str,
        language_id: &str,
        markdown_options: MarkdownOptions,
        fallback: &str,
        previous: Option<String>,
        plugin_dir: &Path,
    ) -> Result<Option<Vec<Run>>> {
        let parser: Box<dyn Parser> = match plugin_format(language_id) {
            Some("markdown") => Box::new(Markdown::new(markdown_options)),
            Some("org") => Box::new(OrgMode::default()),
            Some("typst") => Box::new(Typst),
            Some(_) => Box::new(PlainEnglish),
            None => match region_parser(language_id, markdown_options) {
                Some(parser) => parser,
                None => return Ok(None),
            },
        };
        let document = Document::new_curated(text, &parser);
        let prose = prose_of(document.get_source(), document.get_tokens());

        let english = self.generate_file_dictionary(uri, "en").await?;
        let mut user_words = HashMap::new();
        for id in self.plugins.ids(plugin_dir) {
            let words = self.collect_user_words(uri, &id).await;
            user_words.insert(id, words);
        }

        Ok(Some(self.plugins.runs(
            &prose,
            AutoInput {
                fallback,
                previous,
                english: &english,
                user_words: &user_words,
                plugin_dir,
            },
        )))
    }

    /// The stretches of a document in a set language that no installed language explains. The
    /// other plugins are only loaded and asked when the set language and English leave some.
    async fn unexplained_in_set_language(
        &self,
        uri: &Uri,
        language: &str,
        doc_state: &DocumentState,
        plugin_dir: &Path,
    ) -> Vec<(usize, usize)> {
        let document = &doc_state.document;
        let prose = prose_of(document.get_source(), document.get_tokens());
        let input = |user_words| AutoInput {
            fallback: language,
            previous: None,
            english: doc_state.dict.as_ref(),
            user_words,
            plugin_dir,
        };

        let mut own_words = HashMap::new();
        if language != "en" {
            let words = self.collect_user_words(uri, language).await;
            own_words.insert(language.to_owned(), words);
        }
        let left =
            spans_of_unexplained(&self.plugins.runs_without_others(&prose, &input(&own_words)));
        if left.is_empty() {
            return left;
        }

        let mut others = self.plugins.ids(plugin_dir);
        others.retain(|id| id != language);
        if others.is_empty() {
            return left;
        }
        let mut user_words = own_words.clone();
        for id in others {
            let words = self.collect_user_words(uri, &id).await;
            user_words.insert(id, words);
        }
        spans_of_unexplained(&self.plugins.runs(&prose, input(&user_words)))
    }

    async fn generate_global_dictionary(&self, language: &str) -> Result<MergedDictionary> {
        let mut dict = MergedDictionary::new();
        dict.add_dictionary(FstDictionary::curated());
        let user_dict = self.load_user_dictionary(language).await;
        dict.add_dictionary(Arc::new(user_dict));
        let ws_dict = self.load_workspace_dictionary(language).await;
        dict.add_dictionary(Arc::new(ws_dict));
        Ok(dict)
    }

    async fn generate_file_dictionary(
        &self,
        uri: &Uri,
        language: &str,
    ) -> Result<MergedDictionary> {
        let (global_dictionary, file_dictionary) = tokio::join!(
            self.generate_global_dictionary(language),
            self.load_file_dictionary(uri, language)
        );

        let mut global_dictionary =
            global_dictionary.context("Unable to load the user dictionary.")?;
        global_dictionary.add_dictionary(Arc::new(
            file_dictionary.context("Unable to load the file dictionary.")?,
        ));

        Ok(global_dictionary)
    }

    /// The words from the user, workspace and file dictionaries (without the built-in English
    /// ones), which plugins get as `LintRequest::user_words`.
    async fn collect_user_words(&self, uri: &Uri, language: &str) -> Vec<String> {
        let (user, workspace, file) = tokio::join!(
            self.load_user_dictionary(language),
            self.load_workspace_dictionary(language),
            self.load_file_dictionary(uri, language)
        );

        let mut words: Vec<String> = [Some(user), Some(workspace), file.ok()]
            .into_iter()
            .flatten()
            .flat_map(|dict| {
                dict.words_iter()
                    .map(|w| w.iter().collect::<String>())
                    .collect::<Vec<_>>()
            })
            .collect();
        words.sort();
        words.dedup();
        words
    }

    async fn update_document_from_file(&self, uri: &Uri, language_id: Option<&str>) -> Result<()> {
        let content = tokio::fs::read_to_string(
            uri.to_file_path()
                .ok_or_else(|| anyhow!("Unable to convert URL to file path."))?,
        )
        .await
        .with_context(|| format!("Unable to read from file {uri:?}"))?;

        self.update_document(uri, &content, language_id).await?;
        Ok(())
    }

    /// Returns false if the document was closed or replaced before the update could be applied.
    async fn update_document(
        &self,
        uri: &Uri,
        text: &str,
        language_id: Option<&str>,
    ) -> Result<bool> {
        // Register the open before asking the client for settings. A close or reopen can
        // arrive while we wait, and only the original session should receive this update.
        let session = {
            let mut docs = self.doc_state.lock().await;
            if let Some(language_id) = language_id {
                docs.insert(
                    uri.clone(),
                    DocumentState {
                        uri: uri.clone(),
                        language_id: language_id.to_owned(),
                        ..Default::default()
                    },
                );
            }
            let Some(doc) = docs.get(uri) else {
                return Ok(false);
            };
            doc.session.clone()
        };

        self.pull_config().await;

        // Copy necessary configuration to avoid holding lock.
        let (
            lint_config,
            markdown_options,
            isolate_english,
            dialect,
            max_file_length,
            exclude_patterns,
            configured_language,
            fallback_language,
            plugin_dialect,
            plugin_dir,
        ) = {
            let config = self.config.read().await;
            (
                config.lint_config.clone(),
                config.markdown_options,
                config.isolate_english,
                config.dialect,
                config.max_file_length,
                config.exclude_patterns.clone(),
                config.language.clone(),
                config.fallback_language.clone(),
                config.plugin_dialect.clone(),
                config.plugin_dir.clone(),
            )
        };

        let mut doc_lock = self.doc_state.lock().await;
        let Some(doc_state) = doc_lock
            .get_mut(uri)
            .filter(|doc| Arc::ptr_eq(&doc.session, &session))
        else {
            return Ok(false);
        };

        if !exclude_patterns.is_empty()
            && exclude_patterns.is_match(
                uri.to_file_path()
                    .ok_or_else(|| anyhow!("Unable to convert URI to file path."))?,
            )
        {
            doc_lock.remove(uri);
            return Ok(true);
        }

        if language_id.is_some() {
            doc_state.ignored_lints = self.load_ignored_lints(uri).await.unwrap_or_default();
        }

        let previous = doc_state.language.clone();
        let runs = if configured_language == "auto" {
            self.language_runs(
                uri,
                text,
                &doc_state.language_id,
                markdown_options,
                &fallback_language,
                previous.clone(),
                &plugin_dir,
            )
            .await?
        } else {
            None
        };
        let language = match &runs {
            // Not prose (or nothing that says): as before, else English.
            None if configured_language == "auto" => {
                previous.clone().unwrap_or_else(|| "en".to_owned())
            }
            None => language_id_of(&self.plugins, &configured_language, &plugin_dir),
            Some(runs) => {
                let fallback = language_id_of(&self.plugins, &fallback_language, &plugin_dir);
                main_language(runs, previous.as_deref(), &fallback)
            }
        };
        let mut unexplained = spans_of_unexplained(runs.as_deref().unwrap_or_default());
        // Text in a language that is not installed is told apart in a set language too.
        let is_set = configured_language != "auto";
        // The other languages of a document in more than one.
        let present: BTreeSet<String> = runs
            .iter()
            .flatten()
            .map(|run| run.language.clone())
            .collect();
        let runs = runs.filter(|_| present.len() > 1);
        if let Some(runs) = &runs {
            info!(
                "Languages of {}: {}",
                uri.as_str(),
                runs.iter()
                    .map(|r| format!("{} {}..{}", r.language, r.start, r.end))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        } else if configured_language == "auto" && previous.as_ref() != Some(&language) {
            info!("Language of {}: {language}", uri.as_str());
        }

        // Documents in a plugin language are linted by the plugin; building the English linter
        // for them would only waste time and memory.
        let is_english = match &runs {
            Some(_) => present.contains("en"),
            None => language == "en",
        };
        let dictionary_language = if is_english { "en" } else { language.as_str() };

        let mut dict = self
            .generate_file_dictionary(uri, dictionary_language)
            .await
            .context("Unable to generate the file dictionary.")?;
        // A word added to this file's dictionary counts in whichever of its languages.
        for other in present.iter().filter(|_| runs.is_some()) {
            if other != dictionary_language {
                dict.add_dictionary(Arc::new(
                    self.load_file_dictionary(uri, other)
                        .await
                        .context("Unable to load the file dictionary.")?,
                ));
            }
        }
        let dict = Arc::new(dict);

        // A new document has no language yet, so its linter is built here as well.
        let language_changed = doc_state.language.as_deref() != Some(language.as_str());
        doc_state.language = Some(language.clone());

        if language_changed || doc_state.dict != dict {
            doc_state.dict = dict.clone();
            if is_english {
                info!("Constructing new linter because of modified language or dictionary.");
                doc_state.linter = LintGroup::new_curated(dict.clone(), dialect)
                    .with_lint_config(lint_config.clone());
            }
        }

        let language_id = &doc_state.language_id;

        doc_state.plugin = None;
        doc_state.mixed = None;
        // Prose goes to the plugin whole. Of anything else (source code, TeX, HTML, a commit
        // message) Harper's own parser finds the text, and the plugin is told where it is.
        let comment_parser = CommentParser::new_from_language_id(language_id, markdown_options);
        let whole_format = plugin_format(language_id);
        let plugin_languages: Vec<String> = match &runs {
            Some(_) => present.iter().filter(|l| *l != "en").cloned().collect(),
            None if language != "en" => vec![language.clone()],
            None => Vec::new(),
        };
        if !plugin_languages.is_empty() {
            let format = whole_format
                .or_else(|| region_parser(language_id, markdown_options).map(|_| "plain"));
            let mut linters = Vec::new();
            match format {
                Some(format) => {
                    // Names from the code are not misspellings in the comments next to them.
                    let names: Vec<String> = comment_parser
                        .as_ref()
                        .and_then(|p| {
                            p.create_ident_dict(&Arc::new(text.chars().collect::<Vec<_>>()))
                        })
                        .map(|dict| {
                            dict.words_iter()
                                .map(|w| w.iter().collect::<String>())
                                .collect()
                        })
                        .unwrap_or_default();
                    for plugin_language in &plugin_languages {
                        let mut user_words = self.collect_user_words(uri, plugin_language).await;
                        user_words.extend(names.iter().cloned());
                        let linter = self.plugins.linter_for(
                            plugin_language,
                            &plugin_dir,
                            format,
                            &lint_config,
                            user_words,
                            &[
                                plugin_dialect.as_deref().unwrap_or_default(),
                                &configured_language,
                            ],
                        );
                        if let Some(linter) = linter {
                            linters.push((plugin_language.clone(), linter));
                        }
                    }
                }
                None => warn!("Plugin languages cannot lint `{language_id}` documents."),
            }
            match runs {
                Some(runs) => {
                    doc_state.mixed = Some(Mixed {
                        runs,
                        plugins: linters,
                    });
                }
                None => match linters.pop() {
                    Some((_, linter)) => doc_state.plugin = Some(linter),
                    None => {
                        doc_lock.remove(uri);
                        return Ok(true);
                    }
                },
            }
        }

        async fn use_ident_dict<'a>(
            backend: &'a Backend,
            new_dict: Arc<MutableDictionary>,
            parser: impl Parser + 'static,
            uri: &'a Uri,
            doc_state: &'a mut DocumentState,
            lint_config: &FlatConfig,
            dialect: Dialect,
        ) -> Result<Box<dyn Parser>> {
            if doc_state.ident_dict != new_dict {
                info!("Constructing new linter because of modified ident dictionary.");
                doc_state.ident_dict = new_dict.clone();

                // The dictionary of the English linter, also in a document mostly in
                // another language.
                let language = match &doc_state.mixed {
                    Some(_) => "en".to_owned(),
                    None => doc_state
                        .language
                        .clone()
                        .unwrap_or_else(|| "en".to_owned()),
                };
                let mut merged = backend.generate_file_dictionary(uri, &language).await?;
                merged.add_dictionary(new_dict);
                let merged = Arc::new(merged);

                doc_state.linter = LintGroup::new_curated(merged.clone(), dialect)
                    .with_lint_config(lint_config.clone());
                doc_state.dict = merged;
            }

            Ok(Box::new(CollapseIdentifiers::new(
                Box::new(parser),
                Box::new(doc_state.dict.clone()),
            )))
        }

        let source: Vec<char> = text.chars().collect();
        let ts_parser = CommentParser::new_from_language_id(language_id, markdown_options);
        let parser: Option<Box<dyn Parser>> = match language_id.as_str() {
            _ if ts_parser.is_some() && !is_english => Some(Box::new(ts_parser.unwrap())),
            _ if ts_parser.is_some() => {
                let ts_parser = ts_parser.unwrap();

                if let Some(new_dict) = ts_parser.create_ident_dict(&Arc::new(source)) {
                    Some(
                        use_ident_dict(
                            self,
                            Arc::new(new_dict),
                            ts_parser,
                            uri,
                            doc_state,
                            &lint_config,
                            dialect,
                        )
                        .await?,
                    )
                } else {
                    Some(Box::new(ts_parser))
                }
            }
            "lhaskell" | "literate haskell" => {
                let parser = LiterateHaskellParser::new_markdown(markdown_options);

                if let Some(new_dict) =
                    parser.create_ident_dict(&Arc::new(source), markdown_options)
                {
                    Some(
                        use_ident_dict(
                            self,
                            Arc::new(new_dict),
                            parser,
                            uri,
                            doc_state,
                            &lint_config,
                            dialect,
                        )
                        .await?,
                    )
                } else {
                    Some(Box::new(parser))
                }
            }
            "mail" => Some(Box::new(PlainEnglish)),
            "markdown" | "quarto" | "rmarkdown" | "rmd" => {
                Some(Box::new(Markdown::new(markdown_options)))
            }
            "org" => Some(Box::new(OrgMode::default())),
            "plaintext" | "text" => Some(Box::new(PlainEnglish)),
            "typst" => Some(Box::new(Typst)),
            _ => region_parser(language_id, markdown_options),
        };

        match parser {
            None => {
                doc_lock.remove(uri);
            }
            Some(mut parser) => {
                if isolate_english {
                    parser = Box::new(IsolateEnglish::new(parser, doc_state.dict.clone()));
                }
                // The plugin lints the text; Harper's English models have no use for it.
                if !is_english {
                    parser = Box::new(NotEnglish(parser));
                }

                doc_state.clear_published();

                // Don't lint on documents larger than the configured maximum length.
                if text.len() <= max_file_length {
                    doc_state.document = Document::new(text, &parser, &doc_state.dict);
                    if is_set {
                        unexplained = self
                            .unexplained_in_set_language(uri, &language, doc_state, &plugin_dir)
                            .await;
                    }
                    doc_state.unexplained = unexplained;
                    if whole_format.is_none() {
                        let regions = comment_regions(&doc_state.document);
                        doc_state.limit_plugins(&regions);
                    }
                } else {
                    // Ensures that existing lints are cleared when we stop linting the file.
                    // Otherwise, prior lints will remain, and they will quickly fall out of sync
                    // with the document when it is edited.
                    doc_state.document = Document::default();
                    doc_state.unexplained.clear();
                    doc_state.limit_plugins(&[]);
                }
            }
        }

        Ok(true)
    }

    async fn generate_code_actions(
        &self,
        uri: &Uri,
        range: Range,
    ) -> JsonResult<Vec<CodeActionOrCommand>> {
        // Copy necessary configuration to avoid holding lock.
        // `update_document` takes `doc_state` before `config`, so holding a `config` read guard
        // while waiting for `doc_state` deadlocks once a `config` writer is queued.
        let code_action_config = self.config.read().await.code_action_config.clone();

        let mut doc_states = self.doc_state.lock().await;
        let Some(doc_state) = doc_states.get_mut(uri) else {
            return Ok(Vec::new());
        };

        Ok(doc_state.generate_code_actions(range, &code_action_config))
    }

    async fn generate_diagnostics(&self, uri: &Uri) -> Vec<Diagnostic> {
        // Copy necessary configuration to avoid holding lock.
        let diagnostic_severity = {
            let config = self.config.read().await;
            config.diagnostic_severity
        };

        let mut doc_states = self.doc_state.lock().await;
        let Some(doc_state) = doc_states.get_mut(uri) else {
            return Vec::new();
        };

        doc_state.generate_diagnostics(diagnostic_severity)
    }

    async fn publish_diagnostics(&self, uri: &Uri) {
        let diagnostics = self.generate_diagnostics(uri).await;

        let result = PublishDiagnosticsParams {
            uri: uri.clone(),
            diagnostics,
            version: None,
        };

        self.client
            .send_notification::<PublishDiagnostics>(result)
            .await;
    }

    /// The async pending diagnostics are discarded and diagnostics are created
    /// and published immediately.
    async fn publish_diagnostics_immediately(&self, uri: &Uri) {
        self.abort_pending_diagnostics(uri).await;
        self.publish_diagnostics(uri).await;
    }

    /// Update the configuration of the server and publish document updates that
    /// match it.
    async fn update_config_from_obj(&self, json_obj: Value) {
        if let Ok(new_config) = Config::from_lsp_config(&self.root.read().await, json_obj)
            .map_err(|err| error!("{err}"))
        {
            let mut config = self.config.write().await;
            *config = new_config;
        }
    }

    async fn pull_config(&self) {
        let mut new_config = self
            .client
            .configuration(vec![ConfigurationItem {
                scope_uri: None,
                section: None,
            }])
            .await
            .unwrap_or(vec![json!({ "harper-ls": {} })]);

        if let Some(first) = new_config.pop() {
            self.update_config_from_obj(first).await;
        }
    }

    /// Aborts a pending diagnostic run, e.g. because the document was changed.
    async fn abort_pending_diagnostics(&self, uri: &Uri) {
        let mut tasks = self.pending_diagnostic_tasks.lock().await;
        if let Some(task) = tasks.remove(uri) {
            task.abort();
        }
    }

    /// Schedule diagnostics in `delay_ms` milliseconds
    /// Configure this with the `diagnosticDelayMs` option.
    /// ```toml
    /// [language-server.harper-ls.config.harper-ls]
    /// diagnosticDelayMs = 1000
    /// ```
    async fn schedule_diagnostics(&self, uri: &Uri, delay_ms: u64) {
        // Keep the document locked through registration so a close cannot miss this task.
        let docs = self.doc_state.lock().await;
        if !docs.contains_key(uri) {
            return;
        }

        let task_uri = uri.clone();
        let backend = self.clone();
        let handle = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            backend.publish_diagnostics(&task_uri).await;
        });

        let mut tasks = self.pending_diagnostic_tasks.lock().await;
        if let Some(previous) = tasks.insert(uri.clone(), handle) {
            previous.abort();
        }
    }
}

impl LanguageServer for Backend {
    async fn initialize(&self, params: InitializeParams) -> JsonResult<InitializeResult> {
        *self.hover_kind.write().await = params
            .capabilities
            .text_document
            .as_ref()
            .and_then(|text_document| text_document.hover.as_ref())
            .and_then(|hover| hover.content_format.as_ref())
            .and_then(|formats| formats.first())
            .cloned();

        if let Some(root) = params
            .workspace_folders
            .as_ref()
            // We take the first workspace folder
            .and_then(|v| v.first())
            .map(|f| &f.uri)
            // Or failing that, the root_uri (which is deprecated in favour of workspace_folders)
            .or(
                #[allow(deprecated)]
                params.root_uri.as_ref(),
            )
            .and_then(|u| u.to_file_path().map(PathBuf::from))
            // Or failing that, the root_path (which is deprecated in favour of root_uri)
            .or(
                #[allow(deprecated)]
                params.root_path.as_deref().map(PathBuf::from),
            )
        {
            // Save the workspace root away for use during the configuration step
            *self.root.write().await = root;
        }

        Ok(InitializeResult {
            server_info: Some(ServerInfo {
                name: "harper-ls".to_owned(),
                version: Some(ls_version().to_owned()),
            }),
            capabilities: ServerCapabilities {
                code_action_provider: Some(CodeActionProviderCapability::Simple(true)),
                hover_provider: Some(HoverProviderCapability::Simple(true)),
                execute_command_provider: Some(ExecuteCommandOptions {
                    commands: vec![
                        "HarperRecordLint".to_owned(),
                        "HarperAddToUserDict".to_owned(),
                        "HarperAddToWSDict".to_owned(),
                        "HarperAddToFileDict".to_owned(),
                        "HarperOpen".to_owned(),
                        "HarperIgnoreLint".to_owned(),
                        "HarperDocumentLanguages".to_owned(),
                    ],
                    ..Default::default()
                }),
                text_document_sync: Some(TextDocumentSyncCapability::Options(
                    TextDocumentSyncOptions {
                        open_close: Some(true),
                        change: Some(TextDocumentSyncKind::FULL),
                        will_save: None,
                        will_save_wait_until: None,
                        save: Some(TextDocumentSyncSaveOptions::Supported(true)),
                    },
                )),
                ..Default::default()
            },
        })
    }

    async fn initialized(&self, _: InitializedParams) {
        self.client
            .log_message(MessageType::INFO, "Server initialized!")
            .await;

        self.pull_config().await;

        let did_change_watched_files = Registration {
            id: "workspace/didChangeWatchedFiles".to_owned(),
            method: "workspace/didChangeWatchedFiles".to_owned(),
            register_options: Some(
                serde_json::to_value(DidChangeWatchedFilesRegistrationOptions {
                    watchers: vec![FileSystemWatcher {
                        glob_pattern: GlobPattern::String("**/*".to_owned()),
                        kind: Some(WatchKind::Delete),
                    }],
                })
                .unwrap(),
            ),
        };
        if let Err(err) = self
            .client
            .register_capability(vec![did_change_watched_files])
            .await
        {
            warn!("Unable to register watch file capability: {}", err);
        }
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        let doc = params.text_document;
        match self
            .update_document(&doc.uri, &doc.text, Some(&doc.language_id))
            .await
        {
            Ok(true) => self.publish_diagnostics_immediately(&doc.uri).await,
            Ok(false) => {}
            Err(err) => error!("{err}"),
        }
    }

    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        let Some(last) = params.content_changes.last() else {
            return;
        };

        match self
            .update_document(&params.text_document.uri, &last.text, None)
            .await
        {
            Ok(true) => {}
            Ok(false) => return,
            Err(err) => {
                error!("{err}");
                return;
            }
        }

        let delay_ms = self.config.read().await.diagnostic_delay_ms;
        if delay_ms > 0 {
            self.schedule_diagnostics(&params.text_document.uri, delay_ms)
                .await;
        } else {
            self.publish_diagnostics(&params.text_document.uri).await;
        }
    }

    async fn did_close(&self, _params: DidCloseTextDocumentParams) {
        let uri = _params.text_document.uri;
        let mut doc_lock = self.doc_state.lock().await;
        doc_lock.remove(&uri);
        self.abort_pending_diagnostics(&uri).await;
        self.client
            .send_notification::<PublishDiagnostics>(PublishDiagnosticsParams {
                uri: uri.clone(),
                diagnostics: vec![],
                version: None,
            })
            .await;
    }

    async fn did_change_watched_files(&self, params: DidChangeWatchedFilesParams) {
        let mut doc_lock = self.doc_state.lock().await;
        let mut uris_to_clear = Vec::new();

        for change in &params.changes {
            if change.typ != FileChangeType::DELETED {
                continue;
            }

            doc_lock.retain(|uri, _| {
                // `change.uri` could be a directory so use `starts_with` instead of `==`.
                let to_remove = uri.as_str().starts_with(change.uri.as_str());

                if to_remove {
                    uris_to_clear.push(uri.clone());
                }

                !to_remove
            });
        }

        for uri in &uris_to_clear {
            self.abort_pending_diagnostics(uri).await;
            self.client
                .send_notification::<PublishDiagnostics>(PublishDiagnosticsParams {
                    uri: uri.clone(),
                    diagnostics: vec![],
                    version: None,
                })
                .await;
        }
    }

    async fn execute_command(&self, params: ExecuteCommandParams) -> JsonResult<Option<Value>> {
        let mut string_args = params
            .arguments
            .iter()
            .map(|v| serde_json::from_value::<String>(v.clone()).unwrap());

        let Some(first) = string_args.next() else {
            return Ok(None);
        };

        info!("Received command: \"{}\"", params.command.as_str());

        match params.command.as_str() {
            "HarperRecordLint" => {
                let Ok(kind) = serde_json::from_str(&first) else {
                    error!("Unable to deserialize RecordKind.");
                    return Ok(None);
                };

                let record = Record::now(kind);

                let mut stats = self.stats.write().await;
                stats.records.push(record);
            }
            "HarperAddToUserDict" => {
                let word = &first.chars().collect::<Vec<_>>();

                let Some(second) = string_args.next() else {
                    return Ok(None);
                };

                let file_uri = second.parse().unwrap();

                let language = self.document_language(&file_uri).await;
                let mut dict = self.load_user_dictionary(&language).await;
                dict.append_word(word, DictWordMetadata::default());
                self.save_user_dictionary(dict)
                    .await
                    .map_err(|err| error!("{err}"))
                    .err();
                self.update_document_from_file(&file_uri, None)
                    .await
                    .map_err(|err| error!("{err}"))
                    .err();
                self.publish_diagnostics_immediately(&file_uri).await;
            }
            "HarperAddToWSDict" => {
                let word = &first.chars().collect::<Vec<_>>();

                let Some(second) = string_args.next() else {
                    return Ok(None);
                };

                let file_uri = second.parse().unwrap();

                let language = self.document_language(&file_uri).await;
                let mut dict = self.load_workspace_dictionary(&language).await;
                dict.append_word(word, DictWordMetadata::default());
                self.save_workspace_dictionary(dict)
                    .await
                    .map_err(|err| error!("{err}"))
                    .err();
                self.update_document_from_file(&file_uri, None)
                    .await
                    .map_err(|err| error!("{err}"))
                    .err();
                self.publish_diagnostics_immediately(&file_uri).await;
            }
            "HarperAddToFileDict" => {
                let word = &first.chars().collect::<Vec<_>>();

                let Some(second) = string_args.next() else {
                    return Ok(None);
                };

                let file_uri = second.parse().unwrap();

                let language = self.document_language(&file_uri).await;
                let mut dict = match self
                    .load_file_dictionary(&file_uri, &language)
                    .await
                    .map_err(|err| error!("{err}"))
                {
                    Ok(dict) => dict,
                    Err(_) => {
                        return Ok(None);
                    }
                };
                dict.append_word(word, DictWordMetadata::default());

                self.save_file_dictionary(&file_uri, &language, dict)
                    .await
                    .map_err(|err| error!("{err}"))
                    .err();
                self.update_document_from_file(&file_uri, None)
                    .await
                    .map_err(|err| error!("{err}"))
                    .err();
                self.publish_diagnostics_immediately(&file_uri).await;
            }
            "HarperOpen" => match open::that(&first) {
                Ok(()) => {
                    let message = format!(r#"Opened "{first}""#);

                    self.client.log_message(MessageType::INFO, &message).await;

                    info!("{}", message);
                }
                Err(err) => {
                    self.client
                        .log_message(MessageType::ERROR, "Unable to open URL")
                        .await;
                    error!("Unable to open URL: {}", err);
                }
            },
            "HarperIgnoreLint" => {
                let Ok(uri) = first.parse() else {
                    error!("Unable to parse URL from command: {first}");
                    return Ok(None);
                };

                let Some(second) = params.arguments.into_iter().nth(1) else {
                    error!("Not enough arguments to HarperIgnoreLint");
                    return Ok(None);
                };

                let Ok(lint) = serde_json::from_value(second) else {
                    error!("Unable to parse lint.");
                    return Ok(None);
                };

                let mut doc_lock = self.doc_state.lock().await;
                let Some(doc_state) = doc_lock.get_mut(&uri) else {
                    error!("Requested document has not been loaded.");
                    return Ok(None);
                };

                doc_state.ignore_lint(&lint);
                if let Err(_err) = self
                    .save_ignored_lints(&uri, &doc_state.ignored_lints)
                    .await
                {
                    error!("Unable to save ignored lints.");
                    return Ok(None);
                }

                drop(doc_lock);

                self.publish_diagnostics_immediately(&uri).await;
            }
            "HarperDocumentLanguages" => {
                let Ok(uri) = first.parse() else {
                    error!("Unable to parse URL from command: {first}");
                    return Ok(None);
                };

                let doc_lock = self.doc_state.lock().await;
                return Ok(doc_lock
                    .get(&uri)
                    .and_then(|doc_state| doc_state.language_ranges())
                    .and_then(|ranges| serde_json::to_value(ranges).ok()));
            }
            _ => (),
        }

        Ok(None)
    }

    async fn did_change_configuration(&self, params: DidChangeConfigurationParams) {
        self.update_config_from_obj(params.settings).await;

        let uris: Vec<Uri> = {
            let mut doc_lock = self.doc_state.lock().await;
            let config_lock = self.config.read().await;

            self.plugins.retry_failed();

            let may_be_english = matches!(config_lock.language.as_str(), "en" | "auto");

            for doc in doc_lock.values_mut() {
                // `update_document` builds a linter only for a document whose language or
                // dictionary changes, so the ones that stay English need theirs from here.
                if !may_be_english || doc.plugin.is_some() {
                    doc.linter = LintGroup::default();
                    continue;
                }
                info!("Constructing new LintGroup for updated configuration.");
                doc.linter = LintGroup::new_curated(doc.dict.clone(), config_lock.dialect)
                    .with_lint_config(config_lock.lint_config.clone());
            }

            doc_lock.keys().cloned().collect()
        };

        for uri in uris {
            self.update_document_from_file(&uri, None)
                .await
                .map_err(|err| error!("{err}"))
                .err();
            self.publish_diagnostics_immediately(&uri).await;
        }
    }

    async fn hover(&self, params: HoverParams) -> JsonResult<Option<Hover>> {
        let uri = &params.text_document_position_params.text_document.uri;
        let position = params.text_document_position_params.position;

        let kind = self.hover_kind.read().await.clone();
        let doc_states = self.doc_state.lock().await;
        let Some(doc_state) = doc_states.get(uri) else {
            return Ok(None);
        };

        Ok(doc_state.generate_hover(position, kind))
    }

    async fn code_action(
        &self,
        params: CodeActionParams,
    ) -> JsonResult<Option<CodeActionResponse>> {
        let actions = self
            .generate_code_actions(&params.text_document.uri, params.range)
            .await?;

        Ok(Some(actions))
    }

    async fn shutdown(&self) -> JsonResult<()> {
        let doc_states = self.doc_state.lock().await;

        // Clears the diagnostics for open buffers.
        for uri in doc_states.keys() {
            self.abort_pending_diagnostics(uri).await;
            let result = PublishDiagnosticsParams {
                uri: uri.clone(),
                diagnostics: vec![],
                version: None,
            };

            self.client
                .send_notification::<PublishDiagnostics>(result)
                .await;
        }

        if self.save_stats().await.is_err() {
            error!("Unable to save stats.")
        }

        Ok(())
    }
}

/// The character ranges of the runs no installed language explains.
fn spans_of_unexplained(runs: &[Run]) -> Vec<(usize, usize)> {
    runs.iter()
        .filter(|run| run.unexplained)
        .map(|run| (run.start, run.end))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tower_lsp_server::{LspService, lsp_types::TextDocumentIdentifier};

    #[tokio::test]
    async fn merges_a_language_dictionary_into_the_shared_one() {
        let dir = std::env::temp_dir().join(format!("harper-ls-dict-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let shared = dir.join("dictionary.txt");
        let slovak = dir.join("dictionary-sk.txt");
        std::fs::write(&shared, "Kubernetes\n").unwrap();
        std::fs::write(&slovak, "Klocok\nKubernetes\n").unwrap();

        Backend::merge_language_dictionary(&shared, "sk", Dialect::American).await;

        let dict = load_dict(&shared, Dialect::American).await.unwrap();
        let mut words: Vec<String> = dict.words_iter().map(|w| w.iter().collect()).collect();
        words.sort();
        assert_eq!(words, ["Klocok", "Kubernetes"]);
        assert!(!slovak.exists());

        // English used the shared file already; nothing to merge.
        Backend::merge_language_dictionary(&shared, "en", Dialect::American).await;
        assert!(shared.exists());

        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The language of a document that is only registered is not chosen yet: `en` here would count
    /// as the language it had before, and short text would never get `fallbackLanguage`.
    #[tokio::test]
    async fn a_document_has_no_language_until_its_first_update() {
        let (service, _socket) = LspService::new(|client| Backend::new(client, Config::default()));
        let backend = service.inner();
        let uri: Uri = "untitled:example".parse().unwrap();

        let config = backend.config.write().await;
        let open = backend.update_document(&uri, "Some text.", Some("markdown"));
        tokio::pin!(open);
        assert!(futures::poll!(&mut open).is_pending());
        assert_eq!(backend.doc_state.lock().await[&uri].language, None);
        assert_eq!(backend.document_language(&uri).await, "en");
        drop(config);

        assert!(open.await.unwrap());
        let docs = backend.doc_state.lock().await;
        assert_eq!(docs[&uri].language.as_deref(), Some("en"));
    }

    #[tokio::test]
    async fn closing_while_loading_config_does_not_reopen_the_document() {
        let (service, _socket) = LspService::new(|client| Backend::new(client, Config::default()));
        let backend = service.inner();
        let uri: Uri = "untitled:example".parse().unwrap();

        let config = backend.config.write().await;
        let open = backend.update_document(&uri, "Some text.", Some("markdown"));
        tokio::pin!(open);
        assert!(futures::poll!(&mut open).is_pending());
        backend
            .did_close(DidCloseTextDocumentParams {
                text_document: TextDocumentIdentifier::new(uri.clone()),
            })
            .await;
        drop(config);

        assert!(!open.await.unwrap());
        assert!(backend.doc_state.lock().await.is_empty());

        backend.schedule_diagnostics(&uri, 1000).await;
        assert!(backend.pending_diagnostic_tasks.lock().await.is_empty());
    }
}
