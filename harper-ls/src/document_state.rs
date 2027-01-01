use crate::config::{CodeActionConfig, DiagnosticSeverity};
use crate::diagnostics::{
    hover_text, lint_to_code_actions, lints_to_diagnostics, rules_at_position,
    unexplained_to_diagnostics,
};
use crate::plugins::{PluginLinter, keep_language};
use crate::pos_conv::{range_to_span, span_to_range};
use harper_core::language_choice::{
    ENGLISH, Run, document_without_words, without_words, words_of_others,
};
use harper_core::linting::{Lint, LintGroup};
use harper_core::spell::{MergedDictionary, MutableDictionary};
use harper_core::{Document, IgnoredLints, Span, TokenKind, remove_overlaps_map};
use harper_core::{Lrc, Token};
use serde::Serialize;
use std::collections::BTreeMap;
use tower_lsp_server::lsp_types::{
    CodeActionOrCommand, Command, Diagnostic, Hover, HoverContents, MarkedString, MarkupContent,
    MarkupKind, NumberOrString, Position, Range, Uri,
};

/// A document in more than one language: which stretch is in which, and the plugins of the
/// ones that are not English.
pub struct Mixed {
    pub runs: Vec<Run>,
    pub plugins: Vec<(String, PluginLinter)>,
}

/// A part of a document and the language it is checked in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LanguageRange {
    /// `None` for text that is not checked, because no installed language explains it.
    pub language: Option<String>,
    pub range: Range,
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
    /// Range of each diagnostic last published for [`Self::document`] and the index of its rule
    /// in [`Self::published_rules`], read by hover. Cleared whenever the document changes.
    pub published: Vec<(Range, usize)>,
    /// Rule names of [`Self::published`], stored once per rule.
    pub published_rules: Vec<String>,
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
            let others = self.words_of_others(ENGLISH);
            let lints = if others.is_empty() {
                self.linter.organized_lints(&self.document)
            } else {
                let document = document_without_words(&self.document, &others, &self.dict);
                self.linter.organized_lints(&document)
            };
            self.linter.config = temp;
            lints
        } else {
            BTreeMap::new()
        };

        if let Some(mixed) = &self.mixed {
            // Every linter gets the whole document, so that markup and sentences stay what they
            // are, without the words of paragraphs it has no say in; of what it says, only that
            // about its own language counts.
            keep_language(&mut lints, &mixed.runs, ENGLISH);
            for (language, plugin) in &mixed.plugins {
                let others = self.words_of_others(language);
                let text = without_words(self.document.get_source(), &others);
                let mut own = plugin.organized_lints(&text);
                keep_language(&mut own, &mixed.runs, language);
                for (rule, list) in own {
                    lints.entry(rule).or_default().extend(list);
                }
            }
        }

        lints
    }

    /// The language of each part of the document, in order. The parts cover the whole document,
    /// and two neighbouring ones differ in their language. `None` before its first update.
    pub fn language_ranges(&self) -> Option<Vec<LanguageRange>> {
        let source = self.document.get_full_content();
        let whole = [(0, source.len(), self.language.as_deref()?)];
        let runs: Vec<(usize, usize, &str)> = match &self.mixed {
            // A document too long to be checked is kept without its text.
            Some(mixed) if !source.is_empty() => mixed
                .runs
                .iter()
                .map(|run| (run.start, run.end, run.language.as_str()))
                .collect(),
            _ => whole.to_vec(),
        };

        // Where the parts start: each run, and each unexplained stretch inside one.
        let mut parts: Vec<(usize, Option<&str>)> = Vec::new();
        for (start, end, language) in runs {
            parts.push((start, Some(language)));
            for &(from, to) in &self.unexplained {
                if from < end && start < to {
                    parts.push((from.max(start), None));
                    if to < end {
                        parts.push((to, Some(language)));
                    }
                }
            }
        }
        // Of two that start at the same place, the first one is empty.
        parts.dedup_by(|next, kept| {
            let empty = next.0 == kept.0;
            if empty {
                *kept = *next;
            }
            empty
        });
        parts.dedup_by_key(|part| part.1);

        let ends = parts.iter().skip(1).map(|part| part.0);
        let ranges = parts
            .iter()
            .zip(ends.chain([source.len()]))
            .map(|(&(start, language), end)| LanguageRange {
                language: language.map(str::to_owned),
                range: span_to_range(source, Span::new(start, end)),
            })
            .collect();
        Some(ranges)
    }

    /// The words the linter of `language` can skip; none in a document in one language.
    fn words_of_others(&self, language: &str) -> Vec<Span<char>> {
        self.mixed.as_ref().map_or_else(Vec::new, |mixed| {
            words_of_others(self.document.get_tokens(), &mixed.runs, language)
        })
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

        // Diagnostics arrive grouped by rule, so each rule name is copied once.
        self.clear_published();
        for diagnostic in &diagnostics {
            let Some(NumberOrString::String(rule)) = &diagnostic.code else {
                continue;
            };
            if self.published_rules.last() != Some(rule) {
                self.published_rules.push(rule.clone());
            }
            self.published
                .push((diagnostic.range, self.published_rules.len() - 1));
        }

        // These explain themselves, so there is no rule for hover to describe.
        diagnostics.extend(unexplained_to_diagnostics(
            self.document.get_full_content(),
            &self.unexplained,
        ));
        diagnostics
    }

    /// Forget the published diagnostics, because the document changed.
    pub fn clear_published(&mut self) {
        self.published.clear();
        self.published_rules.clear();
    }

    /// Hover describing the Harper rules under `position`, written as `kind`, or as a plain string
    /// when the client named no format.
    ///
    /// Reads the diagnostics last published for this document instead of linting again. Empty when
    /// no published Harper diagnostic covers `position`, so the editor can ask another server.
    pub fn generate_hover(&self, position: Position, kind: Option<MarkupKind>) -> Option<Hover> {
        let rules = rules_at_position(&self.published, &self.published_rules, position);

        // The rules of a plugin language are described by the plugin, not by `linter`.
        let mut from_plugin = BTreeMap::new();
        if !rules.is_empty() {
            let mixed = self.mixed.iter().flat_map(|mixed| &mixed.plugins);
            for plugin in self.plugin.iter().chain(mixed.map(|(_, plugin)| plugin)) {
                from_plugin.extend(plugin.rule_descriptions());
            }
        }

        let value = hover_text(
            rules.into_iter().map(|rule| {
                let description = from_plugin
                    .get(rule)
                    .map(String::as_str)
                    .or_else(|| self.linter.rule_description(rule));
                (rule, description.unwrap_or(""))
            }),
            kind.as_ref().unwrap_or(&MarkupKind::PlainText),
        )?;

        let contents = match kind {
            Some(kind) => HoverContents::Markup(MarkupContent { kind, value }),
            None => HoverContents::Scalar(MarkedString::String(value)),
        };

        Some(Hover {
            contents,
            range: None,
        })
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
            published: Vec::new(),
            published_rules: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use harper_core::language_choice::Run;
    use harper_core::linting::{Lint, LintGroup, Linter};
    use harper_core::{Document, Span};
    use tower_lsp_server::lsp_types::{HoverContents, MarkedString, MarkupKind, Position};

    use super::{DocumentState, Mixed};
    use crate::config::DiagnosticSeverity;

    struct FlagFirstThree;

    impl Linter for FlagFirstThree {
        fn lint(&mut self, _document: &Document) -> Vec<Lint> {
            vec![Lint {
                span: Span::new(0, 3),
                message: "flagged".to_owned(),
                ..Lint::default()
            }]
        }

        fn description(&self) -> &str {
            "Flags the first three characters."
        }
    }

    struct FlagSecondToFourth;

    impl Linter for FlagSecondToFourth {
        fn lint(&mut self, _document: &Document) -> Vec<Lint> {
            vec![Lint {
                span: Span::new(1, 4),
                message: "flagged".to_owned(),
                ..Lint::default()
            }]
        }

        fn description(&self) -> &str {
            "Flags the second to fourth characters."
        }
    }

    fn state_with_flag() -> DocumentState {
        let mut state = DocumentState {
            document: Document::new_plain_english_curated("bad word"),
            ..Default::default()
        };
        state.linter.add("FlagWord", FlagFirstThree);
        state.linter.config.set_rule_enabled("FlagWord", true);
        state
    }

    #[test]
    fn hover_includes_rule_name_and_description() {
        let mut state = state_with_flag();
        state.generate_diagnostics(DiagnosticSeverity::Hint);

        let hover = state
            .generate_hover(Position::new(0, 1), Some(MarkupKind::PlainText))
            .expect("lint under the cursor");

        let HoverContents::Markup(contents) = hover.contents else {
            panic!("hover should be markup");
        };

        assert_eq!(contents.kind, MarkupKind::PlainText);
        assert_eq!(
            contents.value,
            "FlagWord: Flags the first three characters."
        );
    }

    #[test]
    fn hover_is_a_plain_string_without_a_client_format() {
        let mut state = state_with_flag();
        state.generate_diagnostics(DiagnosticSeverity::Hint);

        let hover = state
            .generate_hover(Position::new(0, 1), None)
            .expect("lint under the cursor");

        assert_eq!(
            hover.contents,
            HoverContents::Scalar(MarkedString::String(
                "FlagWord: Flags the first three characters.".to_owned()
            ))
        );
    }

    #[test]
    fn hover_is_none_off_the_lint() {
        let mut state = state_with_flag();
        state.generate_diagnostics(DiagnosticSeverity::Hint);

        assert!(
            state
                .generate_hover(Position::new(0, 4), Some(MarkupKind::PlainText))
                .is_none()
        );
    }

    #[test]
    fn hover_uses_utf16_columns() {
        // U+1F600 is two UTF-16 code units, so the flagged "bad" spans columns 2 to 5.
        let mut state = state_with_flag();
        state.document = Document::new_plain_english_curated("\u{1F600}bad word");
        state.linter = LintGroup::empty();
        state.linter.add("FlagWord", FlagSecondToFourth);
        state.linter.config.set_rule_enabled("FlagWord", true);
        state.generate_diagnostics(DiagnosticSeverity::Hint);

        assert!(
            state
                .generate_hover(Position::new(0, 1), Some(MarkupKind::PlainText))
                .is_none()
        );
        assert!(
            state
                .generate_hover(Position::new(0, 2), Some(MarkupKind::PlainText))
                .is_some()
        );
        assert!(
            state
                .generate_hover(Position::new(0, 5), Some(MarkupKind::PlainText))
                .is_none()
        );
    }

    fn state(text: &str) -> DocumentState {
        DocumentState {
            document: Document::new_plain_english_curated(text),
            language: Some("en".to_owned()),
            ..Default::default()
        }
    }

    /// Each part as `language line:character-line:character`.
    fn parts(state: &DocumentState) -> Vec<String> {
        state
            .language_ranges()
            .unwrap()
            .into_iter()
            .map(|part| {
                let (start, end) = (part.range.start, part.range.end);
                format!(
                    "{} {}:{}-{}:{}",
                    part.language.as_deref().unwrap_or("?"),
                    start.line,
                    start.character,
                    end.line,
                    end.character
                )
            })
            .collect()
    }

    #[test]
    fn a_document_in_one_language_is_one_part() {
        assert_eq!(parts(&state("One.\n\nTwo.")), ["en 0:0-2:4"]);
        assert_eq!(parts(&state("")), ["en 0:0-0:0"]);
    }

    #[test]
    fn unexplained_text_has_no_language() {
        let mut state = state("One.\n\nDeux.\n\nThree.");
        state.unexplained = vec![(6, 13)];
        assert_eq!(parts(&state), ["en 0:0-2:0", "? 2:0-4:0", "en 4:0-4:6"]);
        state.unexplained = vec![(0, 6), (6, 19)];
        assert_eq!(parts(&state), ["? 0:0-4:6"]);
    }

    #[test]
    fn a_mixed_document_has_a_part_for_each_stretch() {
        let run = |start, end, language: &str, unexplained| Run {
            start,
            end,
            language: language.to_owned(),
            unexplained,
        };
        // The emoji is one character, but two in the positions of the protocol.
        let mut state = state("🎉 One. Dva. Deux. Drei.");
        state.mixed = Some(Mixed {
            runs: vec![
                run(0, 7, "en", false),
                run(7, 12, "sk", false),
                run(12, 18, "en", true),
                run(18, 23, "sk", true),
            ],
            plugins: Vec::new(),
        });
        state.unexplained = vec![(12, 18), (18, 23)];
        assert_eq!(parts(&state), ["en 0:0-0:8", "sk 0:8-0:13", "? 0:13-0:24"]);
    }

    /// The text of a document over `maxFileLength` is not kept.
    #[test]
    fn a_document_without_its_text_has_its_main_language() {
        let mut state = state("");
        state.language = Some("sk".to_owned());
        state.mixed = Some(Mixed {
            runs: vec![Run {
                start: 0,
                end: 9,
                language: "en".to_owned(),
                unexplained: false,
            }],
            plugins: Vec::new(),
        });
        assert_eq!(parts(&state), ["sk 0:0-0:0"]);
    }

    #[test]
    fn a_document_has_no_language_before_its_first_update() {
        assert!(DocumentState::default().language_ranges().is_none());
    }
}
