use std::{collections::BTreeMap, path::Path, sync::Arc};

use harper_comments::comment_regions;
use hashbrown::HashMap;

use harper_core::{
    language_choice::{ENGLISH, Run, document_without_words, without_words, words_of_others},
    linting::{Lint, LintGroup, LintKind},
    parsers::MarkdownOptions,
    remove_overlaps_map,
    spell::{Dictionary, MergedDictionary},
    weirpack::Weirpack,
};

use crate::{
    LintOptions,
    input::single_input::SingleInputTrait,
    lint::{
        FullInputInfo, InputInfo, JsonFileResult, JsonLint, JsonSpan, LanguageChoice,
        LintOneResult, ReportStyle, file_dict_name, language_dict_path, load_dict,
    },
    lint_reporter::{char_index_to_line_col, single_input_report},
    plugin::{NotEnglish, PluginLinter, format_for_path, prose_of},
};

#[allow(clippy::too_many_arguments)]
pub fn lint_one_input(
    // Common properties of harper-cli
    markdown_options: MarkdownOptions,
    curated_plus_user_dict: &MergedDictionary,
    report_mode: &ReportStyle,
    // Options passed from the user specific to the `lint` subcommand
    lint_options: &LintOptions,
    weirpacks: &[Weirpack],
    file_dict_path: &Path,
    // Are we linting multiple inputs?
    batch_mode: bool,
    // For the current input
    current: InputInfo,
) -> anyhow::Result<LintOneResult> {
    let LintOptions {
        count: _,
        ignore,
        only,
        keep_overlapping_lints,
        dialect,
        weirpack_inputs: _,
        language,
        color: _,
        format: _,
        quiet: _,
        no_parallel: _,
    } = lint_options;

    let mut lint_kinds: HashMap<LintKind, usize> = HashMap::new();
    let mut lint_rules: HashMap<String, usize> = HashMap::new();
    let mut lint_kind_rule_pairs: HashMap<(LintKind, String), usize> = HashMap::new();
    let mut spellos: HashMap<String, usize> = HashMap::new();
    let mut json: Option<JsonFileResult> = None;

    if let Some(single_input) = current.input.try_as_single_ref() {
        // Create a new merged dictionary for this input.
        let mut merged_dictionary = curated_plus_user_dict.clone();

        // If processing a file, try to load its per-file dictionary (English's; a plugin's own
        // is read below, once it is known which plugin lints this input).
        if let Some(file) = single_input.try_as_file_ref() {
            let dict_path = file_dict_path.join(file_dict_name(file.path()));
            if let Ok(file_dictionary) = load_dict(&dict_path) {
                merged_dictionary.add_dictionary(Arc::new(file_dictionary));
                eprintln!(
                    "{}: Note: Using per-file dictionary: {}",
                    current.format_path(),
                    dict_path.display()
                );
            }
        }

        // With a fixed plugin the document only supplies the text and where its prose is, so the
        // English tagger and chunker need not run over it. With `auto`, English may still lint it.
        let loaded = match language {
            LanguageChoice::Plugin(_) => single_input.load_with_parser(
                &NotEnglish(single_input.get_parser(markdown_options)),
                &merged_dictionary,
            ),
            _ => single_input.load(markdown_options, &merged_dictionary),
        };
        match loaded {
            Err(err) => {
                eprintln!("{}", err);
                if matches!(report_mode, ReportStyle::Json) {
                    json = Some(JsonFileResult {
                        file: current.plain_path(),
                        lint_count: 0,
                        lints: vec![],
                        error: Some(err.to_string()),
                    });
                }
            }
            Ok((doc, source)) => {
                // Prose goes to a plugin whole. Of anything else (source code, TeX, ...) the
                // document holds only the text; the plugin gets the whole file and is told
                // where that text is.
                // A plugin cannot read `merged_dictionary`, so it is told the words of this
                // file's own dictionary for its language, for this request only. Like
                // harper-ls, keep them apart from the other languages' words.
                let file_words_of = |id: &str| {
                    single_input
                        .try_as_file_ref()
                        .and_then(|file| {
                            let dir = language_dict_path(file_dict_path, id);
                            load_dict(&dir.join(file_dict_name(file.path()))).ok()
                        })
                        .map(|dict| {
                            dict.words_iter()
                                .map(|w| w.iter().collect::<String>())
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default()
                };
                let format =
                    format_for_path(single_input.try_as_file_ref().map(|f| f.path().as_ref()));
                let regions = format.is_none().then(|| comment_regions(&doc));
                // `--language auto`: which stretch of the input is in which language.
                let runs = match language {
                    LanguageChoice::Auto(plugins, fallback) => {
                        let prose = prose_of(doc.get_source(), doc.get_tokens());
                        let file_words = plugins
                            .iter()
                            .map(|p| (p.id(), file_words_of(&p.id())))
                            .collect();
                        Some(PluginLinter::runs(
                            plugins,
                            &prose,
                            fallback,
                            curated_plus_user_dict,
                            &file_words,
                        ))
                    }
                    _ => None,
                };
                let present = |id: &str| {
                    runs.as_ref()
                        .is_some_and(|runs| runs.iter().any(|run| run.language == id))
                };
                // The linters that have something to say about this input.
                let plugins: Vec<&PluginLinter> = match language {
                    LanguageChoice::English => Vec::new(),
                    LanguageChoice::Plugin(plugin) => vec![plugin],
                    LanguageChoice::Auto(plugins, _) => {
                        plugins.iter().filter(|p| present(&p.id())).collect()
                    }
                };
                let english = match language {
                    LanguageChoice::English => true,
                    LanguageChoice::Plugin(_) => false,
                    LanguageChoice::Auto(..) => plugins.is_empty() || present(ENGLISH),
                };

                // Text in a language that is not installed is said once, not word by word.
                let unexplained: Vec<(usize, usize)> = match language {
                    LanguageChoice::Auto(..) => spans_of_unexplained(runs.as_deref()),
                    LanguageChoice::English | LanguageChoice::Plugin(_) => {
                        let prose = prose_of(doc.get_source(), doc.get_tokens());
                        // The plugin of the set language; none for English.
                        let mut asked = language.plugins().to_vec();
                        let set = asked.first().map_or(ENGLISH.to_owned(), PluginLinter::id);
                        let ask = |plugins: &[PluginLinter]| {
                            let words = plugins
                                .iter()
                                .map(|p| (p.id(), file_words_of(&p.id())))
                                .collect();
                            spans_of_unexplained(Some(&PluginLinter::runs(
                                plugins,
                                &prose,
                                &set,
                                curated_plus_user_dict,
                                &words,
                            )))
                        };
                        // The other plugins are only loaded when the set language and English
                        // leave something.
                        let left = ask(&asked);
                        if left.is_empty() {
                            left
                        } else {
                            let others = PluginLinter::load_all()?;
                            asked.extend(others.into_iter().filter(|p| p.id() != set));
                            ask(&asked)
                        }
                    }
                };

                // The words the linter of a language can skip, in an input in several languages.
                let several = plugins.len() + usize::from(english) > 1;
                let others = |id: &str| match &runs {
                    Some(runs) if several => words_of_others(doc.get_tokens(), runs, id),
                    _ => Vec::new(),
                };

                // Run the linters, getting back a map of rule name -> lints
                let mut named_lints = BTreeMap::new();
                if english {
                    // Create the Lint Group from which we will lint this input, using the combined dictionary and the specified dialect
                    let mut lint_group =
                        LintGroup::new_curated(merged_dictionary.clone().into(), *dialect);

                    for pack in weirpacks {
                        let pack_group = pack.to_lint_group()?;
                        lint_group.merge_from(pack_group);
                    }

                    // Turn specified rules on or off
                    configure_lint_group(&mut lint_group, only, ignore);

                    let skip = others(ENGLISH);
                    named_lints = if skip.is_empty() {
                        lint_group.organized_lints(&doc)
                    } else {
                        let own = document_without_words(&doc, &skip, &merged_dictionary);
                        lint_group.organized_lints(&own)
                    };
                    if several {
                        keep_language(&mut named_lints, runs.as_deref(), ENGLISH);
                    }
                }
                for plugin in &plugins {
                    // Every linter gets the whole input, so that markup and sentences stay what
                    // they are, without the words of paragraphs it has no say in; of what it
                    // says, only that about its own language counts.
                    let mut lints = plugin.organized_lints(
                        &without_words(doc.get_source(), &others(&plugin.id())),
                        format.unwrap_or("plain"),
                        regions.as_deref(),
                        &file_words_of(&plugin.id()),
                        plugin.rule_config(only, ignore)?,
                    )?;
                    filter_rules(&mut lints, only, ignore);
                    if several {
                        keep_language(&mut lints, runs.as_deref(), &plugin.id());
                    }
                    for (rule, list) in lints {
                        named_lints
                            .entry(rule)
                            .or_insert_with(Vec::new)
                            .extend(list);
                    }
                }

                if !unexplained.is_empty() {
                    for list in named_lints.values_mut() {
                        list.retain(|lint| {
                            !unexplained
                                .iter()
                                .any(|&(start, end)| (start..end).contains(&lint.span.start))
                        });
                    }
                    eprintln!(
                        "Note: {}: part of the text is in a language that is not installed and \
                         was not checked.",
                        current.plain_path()
                    );
                }

                // Lint counts, for brief reporting
                let lint_count_before = named_lints.values().map(|v| v.len()).sum::<usize>();
                if !keep_overlapping_lints {
                    remove_overlaps_map(&mut named_lints);
                }
                let lint_count_after = named_lints.values().map(|v| v.len()).sum::<usize>();

                // Extract the lint kinds and rules etc. for reporting
                (lint_kinds, lint_rules) = count_lint_kinds_and_rules(&named_lints);
                lint_kind_rule_pairs = collect_lint_kind_rule_pairs(&named_lints);
                spellos = collect_spellos(&named_lints, doc.get_source());

                // Build JSON result if in JSON mode
                if matches!(report_mode, ReportStyle::Json) {
                    let file = current.plain_path();
                    let source_chars = doc.get_source();
                    let mut lints = Vec::new();

                    for (rule_name, rule_lints) in &named_lints {
                        for lint in rule_lints {
                            let (line, column) =
                                char_index_to_line_col(source_chars, lint.span.start);
                            let matched_text = lint.get_str(source_chars);
                            let suggestions: Vec<String> =
                                lint.suggestions.iter().map(|s| format!("{s}")).collect();
                            lints.push(JsonLint {
                                rule: rule_name.clone(),
                                kind: lint.lint_kind.to_string(),
                                span: JsonSpan {
                                    char_start: lint.span.start,
                                    char_end: lint.span.end,
                                },
                                line,
                                column,
                                message: lint.message.clone(),
                                priority: lint.priority,
                                suggestions,
                                matched_text,
                            });
                        }
                    }

                    json = Some(JsonFileResult {
                        file,
                        lint_count: lint_count_after,
                        lints,
                        error: None,
                    });
                }

                single_input_report(
                    &FullInputInfo {
                        input: InputInfo {
                            parent_input_id: current.parent_input_id,
                            input: current.input,
                            color: current.color,
                        },
                        doc,
                        source,
                    },
                    // Linting results of this input
                    &named_lints,
                    (lint_count_before, lint_count_after),
                    &lint_kinds,
                    &lint_rules,
                    // Reporting arguments
                    batch_mode,
                    (report_mode, lint_options.quiet),
                );
            }
        }
    }

    Ok(LintOneResult {
        lint_kinds,
        lint_rules,
        lint_kind_rule_pairs,
        spellos,
        json,
    })
}

/// Keeps the lints that start in a stretch of `language`.
fn keep_language(lints: &mut BTreeMap<String, Vec<Lint>>, runs: Option<&[Run]>, language: &str) {
    let Some(runs) = runs else {
        return;
    };
    for list in lints.values_mut() {
        list.retain(|lint| {
            runs.iter().any(|run| {
                run.language == language
                    && run.start <= lint.span.start
                    && lint.span.start < run.end
            })
        });
    }
    lints.retain(|_, list| !list.is_empty());
}

/// `--only` and `--ignore` for plugin languages, whose rules are not known up front.
fn filter_rules(
    lints: &mut BTreeMap<String, Vec<Lint>>,
    only: &Option<Vec<String>>,
    ignore: &Option<Vec<String>>,
) {
    lints.retain(|rule, _| {
        only.as_ref().is_none_or(|o| o.contains(rule))
            && !ignore.as_ref().is_some_and(|i| i.contains(rule))
    });
}

fn configure_lint_group(
    lint_group: &mut LintGroup,
    only: &Option<Vec<String>>,
    ignore: &Option<Vec<String>>,
) {
    if let Some(rules) = only {
        lint_group.set_all_rules_to(Some(false));
        rules
            .iter()
            .for_each(|rule| lint_group.config.set_rule_enabled(rule, true));
    }

    if let Some(rules) = ignore {
        rules
            .iter()
            .for_each(|rule| lint_group.config.set_rule_enabled(rule, false));
    }

    // Have all rules been disabled somehow?
    if !lint_group
        .iter_keys()
        .any(|rule| lint_group.config.is_rule_enabled(rule))
    {
        eprintln!("Warning: No rules are enabled.");
    }
}

fn count_lint_kinds_and_rules(
    named_lints: &BTreeMap<String, Vec<Lint>>,
) -> (HashMap<LintKind, usize>, HashMap<String, usize>) {
    let mut kinds = HashMap::new();
    let mut rules = HashMap::new();

    for (rule_name, lints) in named_lints {
        lints
            .iter()
            .for_each(|lint| *kinds.entry(lint.lint_kind).or_insert(0) += 1);

        if !lints.is_empty() {
            *rules.entry(rule_name.to_string()).or_insert(0) += lints.len();
        }
    }

    (kinds, rules)
}

fn collect_lint_kind_rule_pairs(
    named_lints: &BTreeMap<String, Vec<Lint>>,
) -> HashMap<(LintKind, String), usize> {
    let mut pairs = HashMap::new();

    for (rule_name, lints) in named_lints {
        for lint in lints {
            pairs
                .entry((lint.lint_kind, rule_name.to_string()))
                .and_modify(|count| *count += 1)
                .or_insert(1);
        }
    }

    pairs
}

fn collect_spellos(
    named_lints: &BTreeMap<String, Vec<Lint>>,
    source: &[char],
) -> HashMap<String, usize> {
    named_lints
        .get("SpellCheck")
        .into_iter()
        .flatten()
        .map(|lint| lint.get_str(source))
        .fold(HashMap::new(), |mut acc, spello| {
            *acc.entry(spello).or_insert(0) += 1;
            acc
        })
}

/// The character ranges of the runs no installed language explains.
fn spans_of_unexplained(runs: Option<&[Run]>) -> Vec<(usize, usize)> {
    runs.unwrap_or_default()
        .iter()
        .filter(|run| run.unexplained)
        .map(|run| (run.start, run.end))
        .collect()
}
