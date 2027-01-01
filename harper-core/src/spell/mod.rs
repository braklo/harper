//! Contains the relevant code for performing dictionary lookups and spellchecking (i.e. fuzzy
//! dictionary lookups).

use itertools::Itertools;
use smallvec::ToSmallVec;

use crate::{CharString, CharStringExt, Dialect, DictWordMetadata};

pub use self::dictionary::Dictionary;
pub use self::fst_dictionary::FstDictionary;
pub use self::merged_dictionary::MergedDictionary;
pub use self::merged_dictionary::word_hash;
pub use self::mutable_dictionary::MutableDictionary;
pub use self::suggestion_hints::{EditKind, SuggestionHints};
pub use self::surrounding_words::{context_word, surrounding_words};
pub use self::trie_dictionary::TrieDictionary;
pub use self::word_id::{CanonicalWordId, CaseFoldedWordId};

mod dictionary;
// The fuzzy-search helpers in here are reused by other languages' dictionaries.
pub mod fst_dictionary;
mod merged_dictionary;
mod mutable_dictionary;
// Public so that other languages can expand their own word lists and annotations.
pub mod rune;
mod sorted_words;
mod suggestion_hints;
mod surrounding_words;
mod trie_dictionary;
mod word_id;
pub mod word_map;

#[derive(PartialEq, Debug, Hash, Eq)]
pub struct FuzzyMatchResult<'a> {
    pub word: &'a [char],
    pub edit_distance: u8,
    pub metadata: std::borrow::Cow<'a, DictWordMetadata>,
}

impl PartialOrd for FuzzyMatchResult<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        self.edit_distance.partial_cmp(&other.edit_distance)
    }
}

/// Returns whether the two words are the same, expect that one is written
/// with 'ou' and the other with 'o'.
///
/// E.g. "color" and "colour"
fn is_ou_misspelling(a: &[char], b: &[char]) -> bool {
    if a.len().abs_diff(b.len()) != 1 {
        return false;
    }

    let mut a_iter = a.iter();
    let mut b_iter = b.iter();

    loop {
        match (
            a_iter.next().map(char::to_ascii_lowercase),
            b_iter.next().map(char::to_ascii_lowercase),
        ) {
            (Some('o'), Some('o')) => {
                let mut a_next = a_iter.next().map(char::to_ascii_lowercase);
                let mut b_next = b_iter.next().map(char::to_ascii_lowercase);
                if a_next != b_next {
                    if a_next == Some('u') {
                        a_next = a_iter.next().map(char::to_ascii_lowercase);
                    } else if b_next == Some('u') {
                        b_next = b_iter.next().map(char::to_ascii_lowercase);
                    }

                    if a_next != b_next {
                        return false;
                    }
                }
            }
            (Some(a_char), Some(b_char)) => {
                if !a_char.eq_ignore_ascii_case(&b_char) {
                    return false;
                }
            }
            (None, None) => return true,
            _ => return false,
        }
    }
}

/// Returns whether the two words are the same, expect for a single confusion of:
///
/// - `s` and `z`. E.g."realize" and "realise"
/// - `s` and `c`. E.g. "defense" and "defence"
/// - `k` and `c`. E.g. "skepticism" and "scepticism"
fn is_cksz_misspelling(a: &[char], b: &[char]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    if a.is_empty() {
        return true;
    }

    // the first character must be the same
    if !a[0].eq_ignore_ascii_case(&b[0]) {
        return false;
    }

    let mut found = false;
    for (a_char, b_char) in a.iter().copied().zip(b.iter().copied()) {
        let a_char = a_char.to_ascii_lowercase();
        let b_char = b_char.to_ascii_lowercase();

        if a_char != b_char {
            if (a_char == 's' && b_char == 'z')
                || (a_char == 'z' && b_char == 's')
                || (a_char == 's' && b_char == 'c')
                || (a_char == 'c' && b_char == 's')
                || (a_char == 'k' && b_char == 'c')
                || (a_char == 'c' && b_char == 'k')
            {
                if found {
                    return false;
                }
                found = true;
            } else {
                return false;
            }
        }
    }

    found
}

/// Returns whether the two words are the same, expect that one is written
/// with '-er' and the other with '-re'.
///
/// E.g. "meter" and "metre"
fn is_er_misspelling(a: &[char], b: &[char]) -> bool {
    if a.len() != b.len() || a.len() <= 4 {
        return false;
    }

    let len = a.len();
    let a_suffix = [&a[len - 2], &a[len - 1]].map(char::to_ascii_lowercase);
    let b_suffix = [&b[len - 2], &b[len - 1]].map(char::to_ascii_lowercase);

    if a_suffix == ['r', 'e'] && b_suffix == ['e', 'r']
        || a_suffix == ['e', 'r'] && b_suffix == ['r', 'e']
    {
        return a[0..len - 2]
            .iter()
            .copied()
            .zip(b[0..len - 2].iter().copied())
            .all(|(a_char, b_char)| a_char.eq_ignore_ascii_case(&b_char));
    }

    false
}

/// Returns whether the two words are the same, expect that one is written
/// with 'll' and the other with 'l'.
///
/// E.g. "traveller" and "traveler"
fn is_ll_misspelling(a: &[char], b: &[char]) -> bool {
    if a.len().abs_diff(b.len()) != 1 {
        return false;
    }

    let mut a_iter = a.iter();
    let mut b_iter = b.iter();

    loop {
        match (
            a_iter.next().map(char::to_ascii_lowercase),
            b_iter.next().map(char::to_ascii_lowercase),
        ) {
            (Some('l'), Some('l')) => {
                let mut a_next = a_iter.next().map(char::to_ascii_lowercase);
                let mut b_next = b_iter.next().map(char::to_ascii_lowercase);
                if a_next != b_next {
                    if a_next == Some('l') {
                        a_next = a_iter.next().map(char::to_ascii_lowercase);
                    } else if b_next == Some('l') {
                        b_next = b_iter.next().map(char::to_ascii_lowercase);
                    }

                    if a_next != b_next {
                        return false;
                    }
                }
            }
            (Some(a_char), Some(b_char)) => {
                if !a_char.eq_ignore_ascii_case(&b_char) {
                    return false;
                }
            }
            (None, None) => return true,
            _ => return false,
        }
    }
}

pub fn is_th_h_missing(a: &[char], b: &[char]) -> bool {
    a.iter().any(|c| c.eq_ignore_ascii_case(&'t'))
        && b.iter()
            .tuple_windows()
            .any(|(a, b)| a.eq_ignore_ascii_case(&'t') && b.eq_ignore_ascii_case(&'h'))
}

/// Returns whether the two words are the same, except that one is written
/// with 'ay' and the other with 'ey'.
///
/// E.g. "gray" and "grey"
fn is_ay_ey_misspelling(a: &[char], b: &[char]) -> bool {
    if a.len() != b.len() {
        return false;
    }

    let mut found_ay_ey = false;
    let mut a_iter = a.iter();
    let mut b_iter = b.iter();

    while let (Some(&a_char), Some(&b_char)) = (a_iter.next(), b_iter.next()) {
        if a_char.eq_ignore_ascii_case(&b_char) {
            continue;
        }

        // Check for 'a'/'e' difference
        if (a_char.eq_ignore_ascii_case(&'a') && b_char.eq_ignore_ascii_case(&'e'))
            || (a_char.eq_ignore_ascii_case(&'e') && b_char.eq_ignore_ascii_case(&'a'))
        {
            // Check if next character is 'y' for both
            if let (Some(&a_next), Some(&b_next)) = (a_iter.next(), b_iter.next())
                && a_next.eq_ignore_ascii_case(&'y')
                && b_next.eq_ignore_ascii_case(&'y')
            {
                if found_ay_ey {
                    return false; // More than one ay/ey difference
                }
                found_ay_ey = true;
                continue;
            }
        }
        return false; // Non-ay/ey difference found
    }

    if !found_ay_ey {
        return false;
    }
    found_ay_ey
}

/// Returns whether the two words are the same, except that one is written
/// with 'ei' and the other with 'ie'.
///
/// E.g. "recieved" instead of "received", "cheif" instead of "chief"
fn is_ei_ie_misspelling(a: &[char], b: &[char]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut found_ei_ie = false;
    let mut a_iter = a.iter();
    let mut b_iter = b.iter();

    while let (Some(&a_char), Some(&b_char)) = (a_iter.next(), b_iter.next()) {
        if a_char.eq_ignore_ascii_case(&b_char) {
            continue;
        }

        // Check for 'e' vs 'i' in first position
        if a_char.eq_ignore_ascii_case(&'e') && b_char.eq_ignore_ascii_case(&'i') {
            if let (Some(&a_next), Some(&b_next)) = (a_iter.next(), b_iter.next()) {
                // Next chars must be 'i' and 'e' respectively
                if a_next.eq_ignore_ascii_case(&'i') && b_next.eq_ignore_ascii_case(&'e') {
                    if found_ei_ie {
                        return false; // More than one ei/ie difference
                    }
                    found_ei_ie = true;
                    continue;
                }
            }
        }
        // Check for 'i' vs 'e' in first position
        else if a_char.eq_ignore_ascii_case(&'i')
            && b_char.eq_ignore_ascii_case(&'e')
            && let (Some(&a_next), Some(&b_next)) = (a_iter.next(), b_iter.next())
        {
            // Next chars must be 'e' and 'i' respectively
            if a_next.eq_ignore_ascii_case(&'e') && b_next.eq_ignore_ascii_case(&'i') {
                if found_ei_ie {
                    return false; // More than one ei/ie difference
                }
                found_ei_ie = true;
                continue;
            }
        }
        return false;
    }
    found_ei_ie
}

/// Scores a possible spelling suggestion based on possible relevance to the user.
///
/// Lower = better.
fn score_suggestion(misspelled_word: &[char], sug: &FuzzyMatchResult) -> i32 {
    if misspelled_word.is_empty() || sug.word.is_empty() {
        return i32::MAX;
    }

    base_score(misspelled_word, sug) + english_score(misspelled_word, sug)
}

/// The part of [`score_suggestion`] that holds for any language: edit distance,
/// the first letter, apostrophes and common words. Lower = better.
///
/// Both words must be non-empty.
fn base_score(misspelled_word: &[char], sug: &FuzzyMatchResult) -> i32 {
    let mut score = sug.edit_distance as i32 * 10;

    // People are much less likely to mistype the first letter.
    if misspelled_word
        .first()
        .unwrap()
        .eq_ignore_ascii_case(sug.word.first().unwrap())
    {
        score -= 10;
    }

    // Promote suggestions that differ only by an apostrophe
    let check_apostrophe_diff = |longer: &[char], shorter: &[char]| -> bool {
        if let Some(pos) = longer.iter().position(|&c| c == '\'' || c == '’') {
            longer.len() - 1 == shorter.len()
                && longer.starts_with(&shorter[..pos])
                && longer.ends_with(&shorter[pos..])
        } else {
            false
        }
    };

    match (
        misspelled_word.len() as i32 - sug.word.len() as i32,
        sug.metadata.is_apostrophized(),
    ) {
        (1, _)
            if (misspelled_word.contains(&'\'') || misspelled_word.contains(&'\u{2019}'))
                && check_apostrophe_diff(misspelled_word, sug.word) =>
        {
            score -= 8
        }
        (-1, true) if check_apostrophe_diff(sug.word, misspelled_word) => score -= 8,
        _ => {} // not a single-character apostrophe difference
    }

    // Boost common words.
    if sug.metadata.common && sug.metadata.derived_from.is_none() {
        score -= 4;
    }

    score
}

/// The English-specific part of [`score_suggestion`]: plurals, contractions and
/// spelling patterns of English and its dialects. Languages with
/// [`SuggestionHints`] are ranked without it.
///
/// Both words must be non-empty.
fn english_score(misspelled_word: &[char], sug: &FuzzyMatchResult) -> i32 {
    let mut score = 0;

    // If the original word is plural, the correct one probably is too.
    if *misspelled_word.last().unwrap() == 's' && *sug.word.last().unwrap() == 's' {
        score -= 5;
    }

    // For turning words into contractions.
    if sug.word.iter().filter(|c| **c == '\'').count() == 1 {
        score -= 5;
    }

    if is_th_h_missing(misspelled_word, sug.word) {
        score -= 6;
    }

    if !misspelled_word.contains_vowel() && !sug.word.contains_vowel() {
        score += 10;
    }

    // Detect dialect-specific variations
    if sug.edit_distance == 1
        && (is_cksz_misspelling(misspelled_word, sug.word)
            || is_ou_misspelling(misspelled_word, sug.word)
            || is_ll_misspelling(misspelled_word, sug.word)
            || is_ay_ey_misspelling(misspelled_word, sug.word)
            || is_th_h_missing(misspelled_word, sug.word))
    {
        score -= 6;
    }

    if sug.edit_distance <= 2 {
        if is_ei_ie_misspelling(misspelled_word, sug.word) {
            score -= 11;
        }
        if is_er_misspelling(misspelled_word, sug.word) {
            score -= 15;
        }
    }

    score
}

/// Order the suggestions to be shown to the user, each with its score. Lower scores are better.
fn order_suggestions<'b>(
    misspelled_word: &[char],
    matches: Vec<FuzzyMatchResult<'b>>,
) -> Vec<(&'b [char], i32)> {
    matches
        .into_iter()
        .map(|v| (v.word, score_suggestion(misspelled_word, &v)))
        .sorted_by_key(|(_, score)| *score)
        .collect()
}

/// Get the closest matches in the provided [`Dictionary`] and rank them
/// Implementation is left up to the underlying dictionary.
pub fn suggest_correct_spelling<'a>(
    misspelled_word: &[char],
    result_limit: usize,
    max_edit_dist: u8,
    dictionary: &'a impl Dictionary,
) -> Vec<&'a [char]> {
    let matches: Vec<FuzzyMatchResult> = dictionary
        .fuzzy_match(misspelled_word, max_edit_dist, result_limit)
        .into_iter()
        .collect();

    order_suggestions(misspelled_word, matches)
        .into_iter()
        .map(|(word, _)| word)
        .collect()
}

/// Spelling candidates for a misspelled word with their scores, in Harper's spelling order.
///
/// Widens the edit distance until a match appears.
pub fn spelling_candidates(
    word: &[char],
    dictionary: &impl Dictionary,
    dialect: Dialect,
    limit: usize,
) -> Vec<(CharString, i32)> {
    (2..5)
        .map(|dist| {
            order_suggestions(word, dictionary.fuzzy_match(word, dist, 200))
                .into_iter()
                .filter(|(candidate, _)| {
                    dictionary
                        .get_word_metadata(candidate)
                        .is_some_and(|meta| meta.dialects.is_dialect_enabled(dialect))
                })
                .unique_by(|(candidate, _)| candidate.to_lower())
                .map(|(candidate, score)| (candidate.to_smallvec(), score))
                .take(limit)
                .collect::<Vec<_>>()
        })
        .find(|suggestions| !suggestions.is_empty())
        .unwrap_or_default()
}

/// Like [`suggest_correct_spelling`], ranked with a language's [`SuggestionHints`].
///
/// Candidates that `REP` and `MAP` reach are added to the edit-distance matches,
/// then everything is ordered by the kind of error first (a `MAP` or `REP` hit,
/// a neighbouring key, a transposition, an extra or a missing character, a
/// substitution), by the language-neutral part of the score next and by the
/// `TRY` order last. With empty hints the result is exactly that of
/// [`suggest_correct_spelling`].
pub fn suggest_correct_spelling_with_hints<'a>(
    misspelled_word: &[char],
    result_limit: usize,
    max_edit_dist: u8,
    dictionary: &'a impl Dictionary,
    hints: &SuggestionHints,
) -> Vec<&'a [char]> {
    if hints.is_empty() {
        return suggest_correct_spelling(misspelled_word, result_limit, max_edit_dist, dictionary);
    }

    let mut matches = dictionary.fuzzy_match(misspelled_word, max_edit_dist, result_limit);
    for generated in hints.generate_candidates(misspelled_word, dictionary) {
        if !matches.iter().any(|m| m.word == generated.word) {
            matches.push(generated);
        }
    }

    matches.sort_by_cached_key(|v| {
        let base = if misspelled_word.is_empty() || v.word.is_empty() {
            i32::MAX
        } else {
            base_score(misspelled_word, v)
        };
        (
            hints.classify(misspelled_word, v.word),
            base,
            hints.try_rank(misspelled_word, v.word),
        )
    });

    matches.into_iter().map(|v| v.word).collect()
}

/// Convenience function over [`suggest_correct_spelling`] that does conversions
/// for you.
pub fn suggest_correct_spelling_str(
    misspelled_word: impl Into<String>,
    result_limit: usize,
    max_edit_dist: u8,
    dictionary: &impl Dictionary,
) -> Vec<String> {
    let chars: CharString = misspelled_word.into().chars().collect();
    suggest_correct_spelling(&chars, result_limit, max_edit_dist, dictionary)
        .into_iter()
        .map(|a| a.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use itertools::Itertools;

    use crate::CharStringExt;

    use super::{
        FstDictionary, MutableDictionary, SuggestionHints, suggest_correct_spelling,
        suggest_correct_spelling_str, suggest_correct_spelling_with_hints,
    };
    use crate::DictWordMetadata;

    const RESULT_LIMIT: usize = 200;
    const MAX_EDIT_DIST: u8 = 2;

    fn hinted_dictionary(words: &[&str]) -> MutableDictionary {
        let mut dict = MutableDictionary::new();
        for w in words {
            dict.append_word_str(w, DictWordMetadata::default());
        }
        dict
    }

    fn slovak_hints() -> SuggestionHints {
        SuggestionHints::from_annotations_json(
            r#"{"affixes": {}, "properties": {}, "suggestions": {
                "map": [["a", "á", "ä"], ["c", "č"], ["s", "š"], ["t", "ť"], ["i", "í"]],
                "key": ["qwertzuiopúä", "asdfghjklôň", "yxcvbnm", "ľščťžýáíé"],
                "try": "aoeintsvrlkmdpuhjzácbyčžíšýúťéľôďgfňäóŕxĺ"
            }}"#,
        )
        .unwrap()
    }

    fn to_strings(v: Vec<&[char]>) -> Vec<String> {
        v.into_iter().map(|w| w.iter().collect()).collect()
    }

    #[test]
    fn empty_hints_rank_exactly_as_before() {
        let dict = FstDictionary::curated();
        for word in [
            "hvllo",
            "aout",
            "conciousness",
            "alcaholic",
            "childrens",
            "thats",
        ] {
            let chars: Vec<char> = word.chars().collect();
            assert_eq!(
                suggest_correct_spelling(&chars, RESULT_LIMIT, MAX_EDIT_DIST, &*dict),
                suggest_correct_spelling_with_hints(
                    &chars,
                    RESULT_LIMIT,
                    MAX_EDIT_DIST,
                    &*dict,
                    &SuggestionHints::default()
                ),
                "{word}"
            );
        }
    }

    #[test]
    fn doubled_letter_beats_neighbouring_key() {
        // "o" and "i" are neighbours, so "wirrt" is one key away from "worrt";
        // "wort" is the same word with a key struck twice, the likelier slip.
        let dict = hinted_dictionary(&["wirrt", "wort"]);
        let word: Vec<char> = "worrt".chars().collect();
        let hinted = to_strings(suggest_correct_spelling_with_hints(
            &word,
            RESULT_LIMIT,
            MAX_EDIT_DIST,
            &dict,
            &SuggestionHints::from_annotations_json(r#"{"suggestions": {"key": ["qwertzuiopü"]}}"#)
                .unwrap(),
        ));
        assert_eq!(hinted, ["wort", "wirrt"]);
    }

    #[test]
    fn map_hint_ranks_diacritic_variant_first() {
        let dict = hinted_dictionary(&["bo", "do", "ho", "io", "no", "to", "čo", "ťa"]);
        let word: Vec<char> = "ťo".chars().collect();

        // Positive control: without hints the alphabetically first match wins.
        let plain = to_strings(suggest_correct_spelling(&word, 5, 2, &dict));
        assert_ne!(plain.first().map(String::as_str), Some("to"));

        let hinted = to_strings(suggest_correct_spelling_with_hints(
            &word,
            RESULT_LIMIT,
            MAX_EDIT_DIST,
            &dict,
            &slovak_hints(),
        ));
        assert_eq!(hinted[..2], ["to", "čo"]);
    }

    #[test]
    fn map_hint_finds_word_typed_without_diacritics() {
        let dict = hinted_dictionary(&["šťastní", "stati", "stisni"]);
        let word: Vec<char> = "stastni".chars().collect();

        // "šťastní" is three edits away, beyond the edit-distance search.
        assert!(
            !to_strings(suggest_correct_spelling(&word, 5, 2, &dict))
                .contains(&"šťastní".to_string())
        );

        let hinted = to_strings(suggest_correct_spelling_with_hints(
            &word,
            5,
            2,
            &dict,
            &slovak_hints(),
        ));
        assert_eq!(hinted.first().map(String::as_str), Some("šťastní"));
    }

    #[test]
    fn map_hint_finds_word_that_is_also_a_name() {
        // The dictionary has both the adjective and a form of the surname
        // Šťastný, so the spelling "šťastní" has two capitalizations.
        let dict = hinted_dictionary(&["šťastní", "Šťastní", "stati", "stisni"]);

        for (typed, expected) in [("stastni", "šťastní"), ("Stastni", "Šťastní")] {
            let word: Vec<char> = typed.chars().collect();
            let hinted = to_strings(suggest_correct_spelling_with_hints(
                &word,
                5,
                2,
                &dict,
                &slovak_hints(),
            ));
            assert_eq!(
                hinted.first().map(String::as_str),
                Some(expected),
                "{typed}"
            );
        }
    }

    #[test]
    fn normalizes_weve() {
        let word = ['w', 'e', '’', 'v', 'e'];
        let norm = word.normalized();

        assert_eq!(norm.clone(), vec!['w', 'e', '\'', 'v', 'e'])
    }

    #[test]
    fn punctation_no_duplicates() {
        let results = suggest_correct_spelling_str(
            "punctation",
            RESULT_LIMIT,
            MAX_EDIT_DIST,
            &FstDictionary::curated(),
        );

        assert!(results.iter().all_unique())
    }

    #[test]
    fn youre_contraction() {
        assert_suggests_correction("youre", "you're");
    }

    #[test]
    fn thats_contraction() {
        assert_suggests_correction("thats", "that's");
    }

    #[test]
    fn weve_contraction() {
        assert_suggests_correction("weve", "we've");
    }

    #[test]
    fn this_correction() {
        assert_suggests_correction("ths", "this");
    }

    #[test]
    fn issue_624_no_duplicates() {
        let results = suggest_correct_spelling_str(
            "Semantical",
            RESULT_LIMIT,
            MAX_EDIT_DIST,
            &FstDictionary::curated(),
        );

        assert!(results.iter().all_unique())
    }

    #[test]
    fn issue_182() {
        assert_suggests_correction("Im", "I'm");
    }

    #[test]
    fn fst_spellcheck_hvllo() {
        let results = suggest_correct_spelling_str(
            "hvllo",
            RESULT_LIMIT,
            MAX_EDIT_DIST,
            &FstDictionary::curated(),
        );

        assert!(results.iter().take(3).contains(&"hello".to_string()));
    }

    /// Assert that the default suggestion settings result in a specific word
    /// being in the top three results for a given misspelling.
    #[track_caller]
    fn assert_suggests_correction(misspelled_word: &str, correct: &str) {
        let results = suggest_correct_spelling_str(
            misspelled_word,
            RESULT_LIMIT,
            MAX_EDIT_DIST,
            &FstDictionary::curated(),
        );

        dbg!(&results);

        assert!(results.iter().take(3).contains(&correct.to_string()));
    }

    #[test]
    fn spellcheck_hvllo() {
        assert_suggests_correction("hvllo", "hello");
    }

    #[test]
    fn spellcheck_aout() {
        assert_suggests_correction("aout", "about");
    }

    #[test]
    fn spellchecking_is_deterministic() {
        let results1 = suggest_correct_spelling_str(
            "hello",
            RESULT_LIMIT,
            MAX_EDIT_DIST,
            &FstDictionary::curated(),
        );
        let results2 = suggest_correct_spelling_str(
            "hello",
            RESULT_LIMIT,
            MAX_EDIT_DIST,
            &FstDictionary::curated(),
        );
        let results3 = suggest_correct_spelling_str(
            "hello",
            RESULT_LIMIT,
            MAX_EDIT_DIST,
            &FstDictionary::curated(),
        );

        assert_eq!(results1, results2);
        assert_eq!(results1, results3);
    }

    #[test]
    fn adviced_correction() {
        assert_suggests_correction("adviced", "advised");
    }

    #[test]
    fn aknowledged_correction() {
        assert_suggests_correction("aknowledged", "acknowledged");
    }

    #[test]
    fn alcaholic_correction() {
        assert_suggests_correction("alcaholic", "alcoholic");
    }

    #[test]
    fn slaves_correction() {
        assert_suggests_correction("Slaves", "Slavs");
    }

    #[test]
    fn conciousness_correction() {
        assert_suggests_correction("conciousness", "consciousness");
    }

    #[test]
    fn v_apostrophe_s_suggests_vs() {
        assert_suggests_correction("v's", "vs");
    }

    #[test]
    fn v_apostrophe_typographical_s_suggests_vs() {
        assert_suggests_correction("v’s", "vs");
    }

    #[test]
    fn missing_apostrophe_childrens_suggests_childrens() {
        assert_suggests_correction("childrens", "children's");
    }
}
