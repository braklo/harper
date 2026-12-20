use crate::config::{CodeActionConfig, DiagnosticSeverity};
use crate::diagnostics::{lint_to_code_actions, lints_to_diagnostics, unexplained_to_diagnostics};
use crate::plugins::{PluginLinter, keep_language};
use crate::pos_conv::range_to_span;
use harper_core::language_choice::{ENGLISH, Run};
use harper_core::linting::{Lint, LintGroup};
use harper_core::spell::{MergedDictionary, MutableDictionary};
use harper_core::{Document, IgnoredLints, TokenKind, remove_overlaps_map};
use harper_core::{Lrc, Token};
use std::collections::BTreeMap;
use tower_lsp_server::lsp_types::{CodeActionOrCommand, Command, Diagnostic, Range, Uri};

/// A document in more than one language: which stretch is in which, and the plugins of the
/// ones that are not English.
pub struct Mixed {
    pub runs: Vec<Run>,
    pub plugins: Vec<(String, PluginLinter)>,
}

pub struct DocumentState {
    pub document: Document,
    pub ident_dict: Lrc<MutableDictionary>,
    pub dict: Lrc<MergedDictionary>,
    pub linter: LintGroup,
    /// Set when the document is in a plugin language; it then replaces `linter`.
    pub plugin: Option<PluginLinter>,
    /// Set when the document is in several languages; `linter` then checks its English parts.
    pub mixed: Option<Mixed>,
    /// Character ranges in a language that neither English nor an installed plugin explains.
    /// They get one hint each instead of the lints.
    pub unexplained: Vec<(usize, usize)>,
    /// `en`, or the id of the language plugin that checks this document. `None` until the
    /// document's first update, so that the language of a new document is not taken as chosen.
    pub language: Option<String>,
    pub language_id: String,
    pub session: Lrc<()>,
    pub ignored_lints: IgnoredLints,
    pub uri: Uri,
}

impl DocumentState {
    /// Tells the plugins to lint only the given `(start, end)` character ranges.
    pub fn limit_plugins(&mut self, regions: &[(usize, usize)]) {
        self.plugin = self.plugin.take().map(|p| p.with_regions(regions.to_vec()));
        if let Some(mixed) = &mut self.mixed {
            for (_, plugin) in &mut mixed.plugins {
                *plugin = plugin.clone().with_regions(regions.to_vec());
            }
        }
    }

    pub fn ignore_lint(&mut self, lint: &Lint) {
        self.ignored_lints.ignore_lint(lint, &self.document);
    }

    /// The lints of the document, by rule, without those of text no language explains.
    fn organized_lints(&mut self) -> BTreeMap<String, Vec<Lint>> {
        let mut lints = self.lints_of_every_language();
        for list in lints.values_mut() {
            list.retain(|lint| {
                !self
                    .unexplained
                    .iter()
                    .any(|&(start, end)| (start..end).contains(&lint.span.start))
            });
        }
        lints
    }

    /// The lints of every language the document is in, by rule.
    fn lints_of_every_language(&mut self) -> BTreeMap<String, Vec<Lint>> {
        if let Some(plugin) = &self.plugin {
            return plugin.organized_lints(&self.document.get_full_string());
        }

        let english = self
            .mixed
            .as_ref()
            .is_none_or(|mixed| mixed.runs.iter().any(|run| run.language == ENGLISH));
        let mut lints = if english {
            let temp = self.linter.config.clone();
            self.linter.config.fill_with_curated();
            let lints = self.linter.organized_lints(&self.document);
            self.linter.config = temp;
            lints
        } else {
            BTreeMap::new()
        };

        if let Some(mixed) = &self.mixed {
            // Every linter reads the whole document, so that markup and sentences stay what
            // they are; only what it says about its own language counts.
            keep_language(&mut lints, &mixed.runs, ENGLISH);
            let text = self.document.get_full_string();
            for (language, plugin) in &mixed.plugins {
                let mut own = plugin.organized_lints(&text);
                keep_language(&mut own, &mixed.runs, language);
                for (rule, list) in own {
                    lints.entry(rule).or_default().extend(list);
                }
            }
        }

        lints
    }

    pub fn generate_diagnostics(&mut self, severity: DiagnosticSeverity) -> Vec<Diagnostic> {
        let mut lints = self.organized_lints();

        for value in lints.values_mut() {
            self.ignored_lints.remove_ignored(value, &self.document);
        }

        remove_overlaps_map(&mut lints);

        let mut diagnostics = lints_to_diagnostics(
            self.document.get_full_content(),
            lints
                .iter()
                .map(|(origin_tag, lints)| (origin_tag.as_str(), lints.as_slice())),
            severity,
        );
        diagnostics.extend(unexplained_to_diagnostics(
            self.document.get_full_content(),
            &self.unexplained,
        ));
        diagnostics
    }

    /// Generate code actions results for a selected area.
    pub fn generate_code_actions(
        &mut self,
        range: Range,
        code_action_config: &CodeActionConfig,
    ) -> Vec<CodeActionOrCommand> {
        let mut lints: Vec<Lint> = self.organized_lints().into_values().flatten().collect();

        self.ignored_lints
            .remove_ignored(&mut lints, &self.document);

        lints.sort_by_key(|l| l.priority);

        let source_chars = self.document.get_full_content();

        // Find lints whole span overlaps with range
        let span = range_to_span(source_chars, range).with_len(1);

        let mut actions: Vec<CodeActionOrCommand> = lints
            .into_iter()
            .filter(|lint| lint.span.overlaps_with(span))
            .flat_map(|lint| {
                lint_to_code_actions(&lint, &self.uri, &self.document, code_action_config)
            })
            .collect();

        if let Some(Token {
            kind: TokenKind::Url,
            span,
            ..
        }) = self.document.get_token_at_char_index(span.start)
        {
            actions.push(CodeActionOrCommand::Command(Command::new(
                "Open URL".to_string(),
                "HarperOpen".to_string(),
                Some(vec![self.document.get_span_content_str(span).into()]),
            )))
        }

        actions
    }
}

impl Default for DocumentState {
    fn default() -> Self {
        Self {
            document: Default::default(),
            ident_dict: Default::default(),
            dict: Default::default(),
            linter: Default::default(),
            plugin: None,
            mixed: None,
            unexplained: Vec::new(),
            language: None,
            language_id: Default::default(),
            session: Default::default(),
            ignored_lints: Default::default(),
            uri: "https://example.net".parse().unwrap(),
        }
    }
}
