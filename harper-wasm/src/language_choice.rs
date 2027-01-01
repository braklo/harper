//! `harper_core::language_choice` for JavaScript hosts: the rules that tell which language a text
//! is in. Structured values cross the boundary as JSON, and every position is an offset in
//! characters (code points), not in the UTF-16 units of JavaScript strings.

use harper_core::language_choice::{self, Decision, Evidence, Hints, Sentence};
use harper_plugin_api::{PluginLint, UnknownWords};
use serde::Serialize;
use serde::de::DeserializeOwned;
use wasm_bindgen::prelude::wasm_bindgen;

fn read<T: DeserializeOwned>(json: &str) -> Result<T, String> {
    serde_json::from_str(json).map_err(|err| err.to_string())
}

fn write(value: &impl Serialize) -> String {
    serde_json::to_string(value).unwrap()
}

/// The sentences whose language is decided, as `[{start, end, paragraph}]`.
#[wasm_bindgen]
pub fn language_sentences(text: &str) -> String {
    write(&language_choice::sentences(text))
}

#[wasm_bindgen]
pub fn language_word_count(text: &str) -> usize {
    language_choice::word_count(text)
}

/// The languages, other than English, to ask about a text. Takes [`Hints`].
#[wasm_bindgen]
pub fn language_candidates(hints: &str) -> Result<String, String> {
    Ok(write(&read::<Hints>(hints)?.candidates()))
}

/// Whether English or one of `evidence` (`[[language, Evidence]]`) explains the text.
#[wasm_bindgen]
pub fn language_explained(english: &str, evidence: &str) -> Result<bool, String> {
    Ok(language_choice::explained(
        read(english)?,
        &read::<Vec<(String, Evidence)>>(evidence)?,
    ))
}

/// Whether the text is in a language that is not installed. `english` is what English makes of the
/// text [`language_without_code`], `evidence` as in [`language_explained`], `surroundings` whether
/// the text around it is unexplained.
#[wasm_bindgen]
pub fn language_unexplained(
    english: &str,
    evidence: &str,
    surroundings: bool,
) -> Result<bool, String> {
    Ok(language_choice::unexplained(
        read(english)?,
        &read::<Vec<(String, Evidence)>>(evidence)?,
        surroundings,
    ))
}

/// The text with options, paths, identifiers and the like replaced by spaces, offsets unchanged.
#[wasm_bindgen]
pub fn language_without_code(text: &str) -> String {
    language_choice::without_code(text)
}

/// Whether a language that was not a candidate is the answer for a text nothing explains.
#[wasm_bindgen]
pub fn language_accounts_for(evidence: &str) -> Result<bool, String> {
    Ok(language_choice::accounts_for(read(evidence)?))
}

/// The language of a text.
#[wasm_bindgen]
pub fn language_choose(
    hints: &str,
    words: usize,
    english: &str,
    evidence: &str,
) -> Result<String, String> {
    Ok(language_choice::choose(
        &read(hints)?,
        words,
        read(english)?,
        &read::<Vec<(String, Evidence)>>(evidence)?,
    ))
}

/// Joins sentences of one language into `[{start, end, language, unexplained}]` covering `length`
/// characters. `decisions` holds `{language, unexplained}` of each sentence.
#[wasm_bindgen]
pub fn language_runs(length: usize, sentences: &str, decisions: &str) -> Result<String, String> {
    Ok(write(&language_choice::runs(
        length,
        &read::<Vec<Sentence>>(sentences)?,
        &read::<Vec<Decision>>(decisions)?,
    )))
}

/// What a plugin that cannot say which words it does not know would have answered, worked out
/// from its lints. `language_name` is the plugin's name for its language.
#[wasm_bindgen]
pub fn language_unknown_words_from_lints(
    text: &str,
    lints: &str,
    language_name: &str,
) -> Result<String, String> {
    Ok(write(&UnknownWords::from_lints(
        text,
        &read::<Vec<PluginLint>>(lints)?,
        language_name,
    )))
}

/// The [`Evidence`] in a plugin's answer about the words it does not know.
#[wasm_bindgen]
pub fn language_evidence(unknown_words: &str) -> Result<String, String> {
    Ok(write(&Evidence::from(&read::<UnknownWords>(
        unknown_words,
    )?)))
}

/// Whether the word at `[start, end)`, unknown to the set language, is known to another one.
/// `others` holds, for each other language asked about the same text, the `[start, end]` pairs of
/// the words it does not know.
#[wasm_bindgen]
pub fn language_known_to_another(start: usize, end: usize, others: &str) -> Result<bool, String> {
    let others: Vec<Vec<(usize, usize)>> = read(others)?;
    let others: Vec<&[(usize, usize)]> = others.iter().map(Vec::as_slice).collect();
    Ok(language_choice::known_to_another((start, end), &others))
}
