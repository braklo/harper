//! Which language a text is in, when that is left to Harper (the `auto` language setting), and
//! what to do with text in another language when it is not.
//!
//! Only the rules live here, so that every host decides the same way: nothing in this module
//! loads a language plugin or keeps state. A host says what it knows (the language to assume,
//! which plugins recognize the text, how many words each language does not know) and gets the
//! language back.
//!
//! The work is split so that a host loads as few plugins as it can:
//!
//! 1. [`sentences`] splits a text into the pieces whose language is decided, sentence by sentence.
//! 2. The host asks every installed plugin whether the text is in its language (`detect`, which
//!    is cheap and loads no dictionary) and puts the answers into [`Hints`].
//! 3. [`Hints::candidates`] names the few languages worth asking which words they do not know.
//! 4. [`choose`] decides from their answers ([`Evidence`]).
//! 5. [`runs`] joins neighbouring sentences of one language into the stretches a host lints.
//!
//! Between steps 3 and 4 a host checks whether the answers account for the text at all
//! ([`explained`]). If they do not, it asks the remaining installed languages too and adds the
//! one that knows the words best, if it knows nearly all of them ([`accounts_for`]): a short
//! Slovak message where English is assumed is recognized by no plugin, so nothing else would
//! point to Slovak.
//!
//! A text may also be in a language nobody installed. [`unexplained`] tells from the same answers,
//! and [`Decision`] and [`Run`] carry it, so that a host can say it once instead of reporting
//! every word as misspelled.
//!
//! [`languages_of`] does all of this for a host that can ask its plugins synchronously
//! (see [`Languages`]).
//!
//! # Known weak case
//!
//! A text in a plugin's language where English is the language to assume. Nothing points to the
//! plugin's language, so a sentence is taken for English unless it is long enough for the plugin
//! to recognize it or the plugin knows all its words but one; a short sentence with two unknown
//! words is not. In our measurement 83 % of the Slovak sentences inside English paragraphs and
//! 88 % of those in Slovak paragraphs got the right language that way, against 92 % with Slovak
//! as the language to assume.

use serde::{Deserialize, Serialize};

use crate::parsers::{Parser, PlainEnglish};
use crate::spell::Dictionary;
use crate::{Document, Span, Token, TokenKind};

/// The language Harper itself checks. It is always available and never a plugin.
pub const ENGLISH: &str = "en";

/// From this many words on, a text says enough about its language by itself. A shorter text
/// leans on the language to assume.
pub const MIN_WORDS_FOR_LANGUAGE_DETECTION: usize = 10;

/// How sure a plugin must be that a text is in its language (its answer to `detect`) for the
/// language to be considered.
pub const MIN_CONFIDENCE: f32 = 0.5;

/// The number of words in `text`, not counting numbers and lone punctuation.
pub fn word_count(text: &str) -> usize {
    text.split_whitespace()
        .filter(|w| w.chars().any(char::is_alphabetic))
        .count()
}

/// What one language makes of a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Evidence {
    /// How many words the language counts in the text.
    pub words: usize,
    /// How many of them it does not know.
    pub unknown: usize,
    /// Whether every word it does not know is one of its own, only written without its
    /// diacritics ("Dam" for the Slovak "Dám").
    #[serde(default)]
    pub only_diacritics_missing: bool,
    /// How many of the unknown words are its own, only written without their diacritics.
    #[serde(default)]
    pub diacritics_missing: usize,
}

impl Evidence {
    /// A language that knows every one of `words` words.
    pub fn knows_all(words: usize) -> Self {
        Self {
            words,
            unknown: 0,
            ..Self::default()
        }
    }

    /// One unknown word is a typo or a name, not another language.
    fn mostly_unknown(self) -> bool {
        self.unknown >= 2 && self.unknown * 2 >= self.words
    }
}

/// How sure a plugin is that a text is in its language.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Detected {
    pub language: String,
    /// The plugin's answer to `detect`, 0 to 1.
    pub confidence: f32,
}

/// What a host knows about a text before any language is asked about its words.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Hints {
    /// The language to assume for a text too short to tell: the configured fallback language,
    /// or the fixed language when one is set and only text in another language is looked for.
    pub fallback: String,
    /// The language the same field or document had before, if any.
    #[serde(default)]
    pub previous: Option<String>,
    /// The language of the text around this one (of the paragraph a sentence is in), if known.
    #[serde(default)]
    pub surrounding: Option<String>,
    /// The answers of the installed plugins to `detect`. A plugin that cannot tell is left out.
    #[serde(default)]
    pub detected: Vec<Detected>,
}

impl Hints {
    /// The plugin that is surest the text is in its language, if any is sure enough.
    pub fn recognized(&self) -> Option<&str> {
        let mut best: Option<&Detected> = None;
        for d in &self.detected {
            if d.language != ENGLISH
                && d.confidence >= MIN_CONFIDENCE
                && best.is_none_or(|b| d.confidence > b.confidence)
            {
                best = Some(d);
            }
        }
        best.map(|d| d.language.as_str())
    }

    /// The languages, other than English, to ask which words of the text they do not know: the
    /// language to assume, the languages around the text, and those whose plugin recognizes it.
    /// Languages left out are not loaded for this text at all.
    pub fn candidates(&self) -> Vec<String> {
        let sure = self
            .detected
            .iter()
            .filter(|d| d.confidence >= MIN_CONFIDENCE)
            .map(|d| d.language.as_str());
        let mut out: Vec<String> = Vec::new();
        for id in std::iter::once(self.fallback.as_str())
            .chain(self.surrounding.as_deref())
            .chain(self.previous.as_deref())
            .chain(sure)
        {
            if id != ENGLISH && !id.is_empty() && !out.iter().any(|o| o == id) {
                out.push(id.to_owned());
            }
        }
        out
    }
}

/// The language of a text.
///
/// - `words`: [`word_count`] of the text.
/// - `english`: what English makes of it (see [`english_evidence`]).
/// - `evidence`: what each of [`Hints::candidates`] makes of it. A language that could not be
///   asked is left out.
pub fn choose(
    hints: &Hints,
    words: usize,
    english: Evidence,
    evidence: &[(String, Evidence)],
) -> String {
    let fallback = hints.fallback.as_str();
    let known = |id: &str| {
        evidence
            .iter()
            .find(|(language, _)| language == id)
            .map(|(_, e)| *e)
    };
    let knows_most = |except: Option<&str>| {
        evidence
            .iter()
            .filter(|(id, _)| id != ENGLISH && Some(id.as_str()) != except)
            .min_by_key(|(_, e)| e.unknown)
            .map(|(id, e)| (id.as_str(), *e))
    };
    // The language knows most of the words, so it is this one; but not when English knows even
    // those it does not: "Nice!", "I agree". Unless only diacritics are missing: "Dam to" is
    // Slovak. English may miss one word too, a typo or a name, if the language misses at least
    // two more: "As requested I have rewriten the PR."
    let unless_english = |language: &str, k: Evidence| {
        let english_knows_more = match english.unknown {
            0 => k.unknown > 0,
            1 => k.unknown >= 3,
            _ => false,
        };
        let is_english = english_knows_more && !k.only_diacritics_missing;
        if is_english { ENGLISH } else { language }.to_owned()
    };
    // The language knows few of the words. Another candidate may know more of them, unless
    // English knows more still.
    let best = |first: &str, k: Evidence| {
        let (language, unknown) = knows_most(Some(first))
            .filter(|(_, e)| e.unknown < k.unknown)
            .map(|(id, e)| (id, e.unknown))
            .unwrap_or((first, k.unknown));
        if english.unknown < unknown {
            ENGLISH
        } else {
            language
        }
        .to_owned()
    };

    // A plugin can be wrong about a text, so its words have to agree.
    if let Some(id) = hints.recognized() {
        let k = known(id).unwrap_or(Evidence::knows_all(words));
        return if k.mostly_unknown() {
            best(id, k)
        } else {
            unless_english(id, k)
        };
    }

    // English comes first where it is the language to assume, and for a text that is long enough
    // for its own plugin to have recognized it. Another language then needs English not to know
    // the words. (Dictionaries of other languages know many English words: the German one nearly
    // every word of a simple sentence.)
    if fallback == ENGLISH || words >= MIN_WORDS_FOR_LANGUAGE_DETECTION {
        let english_knows_most = english.words == 0 || english.unknown * 2 < english.words;
        return match knows_most(None) {
            Some((id, e))
                if !english_knows_most
                    && e.unknown * 2 < e.words
                    && e.unknown < english.unknown =>
            {
                id
            }
            _ => ENGLISH,
        }
        .to_owned();
    }

    // English is not kept: a short Slovak text after an English one would be all underlined.
    if let Some(previous) = hints
        .previous
        .as_deref()
        .filter(|p| *p != ENGLISH && *p != fallback)
        && let Some(k) = known(previous).filter(|k| !k.mostly_unknown())
    {
        return unless_english(previous, k);
    }
    let k = known(fallback).unwrap_or(Evidence::knows_all(words));
    if k.mostly_unknown() {
        best(fallback, k)
    } else {
        unless_english(fallback, k)
    }
}

/// What English makes of `text`, with words as English prose is split into them.
pub fn english_evidence(text: &str, dictionary: &impl Dictionary) -> Evidence {
    let (words, unknown) = english_unknown_words(text, dictionary);
    Evidence {
        words,
        unknown: unknown.len(),
        ..Evidence::default()
    }
}

/// The number of words English counts in `text` and the ones it does not know, as character
/// offsets `[start, end)`.
pub fn english_unknown_words(
    text: &str,
    dictionary: &impl Dictionary,
) -> (usize, Vec<(usize, usize)>) {
    english_unknown_words_by(text, |word| dictionary.contains_word(word))
}

/// [`english_unknown_words`] for a host that has no English dictionary loaded, only a way to
/// tell whether English `knows` a word (a word list, for example).
pub fn english_unknown_words_by(
    text: &str,
    knows: impl Fn(&[char]) -> bool,
) -> (usize, Vec<(usize, usize)>) {
    let chars: Vec<char> = text.chars().collect();
    let mut words = 0;
    let mut unknown = Vec::new();
    for token in PlainEnglish.parse(&chars) {
        if token.kind.is_word() {
            words += 1;
            if !knows(token.get_ch(&chars)) {
                unknown.push((token.span.start, token.span.end));
            }
        }
    }
    (words, unknown)
}

/// A piece of a text whose language is decided on its own: a sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sentence {
    /// Character offsets (not bytes, not UTF-16) into the text: `[start, end)`.
    pub start: usize,
    pub end: usize,
    /// Which paragraph of the text the sentence is in, counted from 0.
    pub paragraph: usize,
}

impl Sentence {
    /// The sentence itself.
    pub fn of(&self, text: &str) -> String {
        text.chars()
            .skip(self.start)
            .take(self.end - self.start)
            .collect()
    }
}

/// The sentences of `text`, in order. Pieces without a word (a line of dashes, a lone number)
/// are left out; [`runs`] gives them to the sentence before.
///
/// The split does not depend on the language. A sentence ends at `.`, `!`, `?` or `…` followed by
/// a capital letter or an opening quote or bracket (but not after a number: "on 5. January" in
/// many languages), and at the end of a line that ends a sentence or is followed by a list item.
/// A blank line ends the paragraph. A line break inside a sentence is a space.
pub fn sentences(text: &str) -> Vec<Sentence> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut paragraph = 0;
    let mut paragraph_has_sentence = false;
    let mut start = 0;

    let mut push = |start: usize, end: usize, paragraph: usize| -> bool {
        let piece = &chars[start..end];
        let Some(first) = piece.iter().position(|c| !c.is_whitespace()) else {
            return false;
        };
        let last = piece.iter().rposition(|c| !c.is_whitespace()).unwrap();
        if !piece.iter().any(|c| c.is_alphabetic()) {
            return false;
        }
        out.push(Sentence {
            start: start + first,
            end: start + last + 1,
            paragraph,
        });
        true
    };

    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\n' {
            let next_line = next_non_blank(&chars, i + 1);
            let blank_line = chars[i + 1..next_line].contains(&'\n');
            let before = chars[start..i]
                .iter()
                .rev()
                .find(|c| !c.is_whitespace() && !is_closer(**c));
            let ends_here = before.is_some_and(|c| is_terminator(*c) || *c == ':');
            let list_item = chars
                .get(next_line)
                .is_some_and(|c| matches!(c, '-' | '*' | '•' | '–' | '—' | '+') || c.is_numeric());
            if blank_line || ends_here || list_item {
                paragraph_has_sentence |= push(start, i, paragraph);
                start = i + 1;
                if blank_line && paragraph_has_sentence {
                    paragraph += 1;
                    paragraph_has_sentence = false;
                }
            }
        } else if is_terminator(c) {
            // Closing quotes and brackets belong to the sentence they end.
            let mut end = i + 1;
            while chars
                .get(end)
                .is_some_and(|c| is_terminator(*c) || is_closer(*c))
            {
                end += 1;
            }
            let next = next_non_space(&chars, end);
            let after_number = c == '.' && i > 0 && chars[i - 1].is_numeric();
            let new_sentence = next > end
                && chars
                    .get(next)
                    .is_some_and(|c| c.is_uppercase() || is_opener(*c));
            if new_sentence && !after_number && !chars[end..next].contains(&'\n') {
                paragraph_has_sentence |= push(start, end, paragraph);
                start = end;
            }
            i = end.max(i + 1);
            continue;
        }
        i += 1;
    }
    push(start, chars.len(), paragraph);
    out
}

fn is_terminator(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | '…')
}

fn is_closer(c: char) -> bool {
    matches!(c, '"' | '\'' | '”' | '“' | '’' | '»' | '«' | ')' | ']')
}

fn is_opener(c: char) -> bool {
    matches!(
        c,
        '"' | '\'' | '„' | '“' | '‚' | '‘' | '«' | '»' | '(' | '['
    )
}

/// The first character at or after `from` that is not a space or a tab.
fn next_non_space(chars: &[char], from: usize) -> usize {
    (from..chars.len())
        .find(|i| !matches!(chars[*i], ' ' | '\t' | '\u{a0}'))
        .unwrap_or(chars.len())
}

/// The first character at or after `from` that is not whitespace.
fn next_non_blank(chars: &[char], from: usize) -> usize {
    (from..chars.len())
        .find(|i| !chars[*i].is_whitespace())
        .unwrap_or(chars.len())
}

/// A stretch of a text in one language.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    /// Character offsets into the text: `[start, end)`.
    pub start: usize,
    pub end: usize,
    pub language: String,
    /// See [`Decision::unexplained`].
    #[serde(default)]
    pub unexplained: bool,
}

/// What the rules say about one piece of text.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Decision {
    /// The language to check the text in.
    pub language: String,
    /// Whether the text is in a language that is not installed, as far as the words tell (see
    /// [`unexplained`]). `language` is then only the best of the installed ones, and nearly
    /// every word would be reported as misspelled; a host says once that it has no language for
    /// the text instead.
    #[serde(default)]
    pub unexplained: bool,
}

/// Joins the sentences of a text of `length` characters into stretches of one language that
/// cover the whole text. `decisions` holds what was decided about each of `sentences`. What lies
/// between two sentences goes to the one before; a text without sentences gets no run.
pub fn runs(length: usize, sentences: &[Sentence], decisions: &[Decision]) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::new();
    for (sentence, decision) in sentences.iter().zip(decisions) {
        let start = match out.last_mut() {
            Some(last)
                if last.language == decision.language
                    && last.unexplained == decision.unexplained =>
            {
                continue;
            }
            Some(last) => {
                last.end = sentence.start;
                sentence.start
            }
            None => 0,
        };
        out.push(Run {
            start,
            end: length,
            language: decision.language.clone(),
            unexplained: decision.unexplained,
        });
    }
    out
}

/// The words the linter of `language` need not read in a text with these [`runs`]: those of
/// paragraphs without a word in `language`. A paragraph that has one stays whole, so that its
/// sentences stay what they are.
///
/// A linter that reads a whole text spends most of its time on words it does not know, which is
/// every word of the other languages, only for a host to drop what it says about them. Give it
/// the text without them ([`without_words`], [`document_without_words`]) instead.
pub fn words_of_others(tokens: &[Token], runs: &[Run], language: &str) -> Vec<Span<char>> {
    let is_own = |word: &Token| {
        let run = runs.partition_point(|run| run.end <= word.span.start);
        runs.get(run)
            .is_some_and(|run| run.language == language && !run.unexplained)
    };
    tokens
        .split_inclusive(|token| token.kind.is_paragraph_break())
        .map(|paragraph| paragraph.iter().filter(|token| token.kind.is_word()))
        .filter(|words| !words.clone().any(is_own))
        .flat_map(|words| words.map(|word| word.span))
        .collect()
}

/// `source` with the letters of `words` replaced by a character that is no part of a word, so
/// that markup and offsets stay what they are.
pub fn without_words(source: &[char], words: &[Span<char>]) -> String {
    let mut out = source.to_vec();
    for word in words {
        out[word.start..word.end].fill('·');
    }
    out.into_iter().collect()
}

/// `document` with `words` left out of linting, for the English linter.
pub fn document_without_words(
    document: &Document,
    words: &[Span<char>],
    dictionary: &impl Dictionary,
) -> Document {
    struct Parsed(Vec<Token>);
    impl Parser for Parsed {
        fn parse(&self, _source: &[char]) -> Vec<Token> {
            self.0.clone()
        }
    }

    let mut tokens = document.get_tokens().to_vec();
    for token in &mut tokens {
        if token.kind.is_word()
            && words
                .binary_search_by_key(&token.span.start, |w| w.start)
                .is_ok()
        {
            token.kind = TokenKind::Unlintable;
        }
    }
    Document::new_from_chars(document.get_source().into(), &Parsed(tokens), dictionary)
}

/// What a host does with text in another language than the one the user set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OtherLanguageText {
    /// Check everything in the set language.
    #[default]
    Check,
    /// Leave sentences in another language alone. They are the [`runs`] whose language is not
    /// the set one, with the set language as [`Hints::fallback`].
    Skip,
    /// Check everything, but do not report a word as misspelled when another installed language
    /// knows it (see [`known_to_another`]).
    AcceptWords,
}

/// Whether a word the set language does not know is known to another language. `span` holds the
/// word's character offsets, and `others` the words each other language that was asked about the
/// same text does not know. A language that was not asked is not in `others`.
pub fn known_to_another(span: (usize, usize), others: &[&[(usize, usize)]]) -> bool {
    others.iter().any(|unknown| {
        !unknown
            .iter()
            .any(|other| other.0 < span.1 && span.0 < other.1)
    })
}

/// The languages a host has, for [`languages_of`].
pub trait Languages {
    /// How sure each installed plugin is that `text` is in its language. Plugins that cannot
    /// tell are left out. Must not load a plugin's dictionary.
    fn detect(&mut self, text: &str) -> Vec<Detected>;
    /// What `language` (never English) makes of `text`, or `None` if it cannot be asked.
    fn evidence(&mut self, language: &str, text: &str) -> Option<Evidence>;
    /// What English makes of `text`.
    fn english(&mut self, text: &str) -> Evidence;
    /// Every installed plugin language. They are asked, one after the other, about a text that
    /// neither English nor any of [`Hints::candidates`] explains (see [`explained`]), until one
    /// knows every word of it; the one that [`accounts_for`] the text best is added to the
    /// candidates. A host that must not load further plugins leaves this empty.
    fn installed(&mut self) -> Vec<String> {
        Vec::new()
    }
}

/// Whether a language that was asked accounts for the text: English or a candidate knows most
/// of its words, or a candidate misses only diacritics. When none does, the text may be in a
/// language nothing pointed to (a short text that no plugin recognized, where the language to
/// assume is another one), and a host asks the remaining installed languages before [`choose`],
/// passing on the one that [`accounts_for`] the text best.
pub fn explained(english: Evidence, evidence: &[(String, Evidence)]) -> bool {
    english.words == 0
        || english.unknown * 2 < english.words
        || evidence
            .iter()
            .any(|(_, e)| !e.mostly_unknown() || e.only_diacritics_missing)
}

/// Whether a language nothing pointed to accounts for a text by its words alone: it knows every
/// word, or all but one of at least three (a typo or a name). Anything less is not enough to
/// take a text away from the language to assume (dictionaries know many words of other
/// languages). Of several languages that do, the one with the fewest unknown words is taken.
pub fn accounts_for(evidence: Evidence) -> bool {
    evidence.words > 0 && (evidence.unknown == 0 || (evidence.unknown == 1 && evidence.words >= 3))
}

/// Whether a text is in a language that is not installed: English does not know its words and
/// no installed language explains it either.
///
/// - `english`: what English makes of the text [`without_code`], so that a line of options or
///   identifiers does not pass for a foreign language.
/// - `evidence`: what every other installed language makes of the text. One that was not asked
///   is not known not to explain it.
/// - `surroundings`: whether the text around it is unexplained. A short sentence says too little
///   by itself, but in such a paragraph it is in the paragraph's language.
///
/// English has to miss at least three words and half of them all, which keeps English with a
/// few typos or names out. In a longer text two fifths are enough: English knows many of the
/// short words of French or Spanish.
///
/// English counts no words in a script other than Latin, so a text in Cyrillic or Greek is never
/// unexplained. No word of it is reported as misspelled either.
pub fn unexplained(english: Evidence, evidence: &[(String, Evidence)], surroundings: bool) -> bool {
    let Evidence { words, unknown, .. } = english;
    let half = unknown * 2 >= words;
    let foreign_to_english = if surroundings {
        unknown > 0 && half
    } else {
        unknown >= 3
            && (half || (words >= MIN_WORDS_FOR_LANGUAGE_DETECTION && unknown * 5 >= words * 2))
    };
    foreign_to_english && none_explains(evidence)
}

/// Whether each of the languages misses most of the words. Words that only lack their diacritics
/// are words of the language.
fn none_explains(evidence: &[(String, Evidence)]) -> bool {
    evidence.iter().all(|(_, e)| {
        Evidence {
            unknown: e.unknown.saturating_sub(e.diacritics_missing),
            ..*e
        }
        .mostly_unknown()
    })
}

/// `text` with the pieces that are not words of any language replaced by spaces: options, paths,
/// variables, function calls, names with a digit, an underscore or a capital inside. Offsets stay
/// as they were.
pub fn without_code(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for piece in text.split_inclusive(char::is_whitespace) {
        let word = piece.trim_end();
        if is_code(word) {
            out.extend(word.chars().map(|_| ' '));
            out.push_str(&piece[word.len()..]);
        } else {
            out.push_str(piece);
        }
    }
    out
}

fn is_code(piece: &str) -> bool {
    let core = piece.trim_matches(|c: char| !c.is_alphanumeric());
    if core.is_empty() {
        return false;
    }
    let start = piece.find(core).unwrap_or(0);
    let (before, after) = (&piece[..start], &piece[start + core.len()..]);
    let chars: Vec<char> = core.chars().collect();
    before.contains([
        '-', '/', '\\', '$', '@', '#', '<', '`', '_', '=', '~', '+', '*', '%', '&', '|',
    ]) || after.contains(['=', '/', '\\', '_', '`', '>', '*', '$', '('])
        || chars
            .iter()
            .any(|c| !c.is_alphabetic() && !matches!(c, '\'' | '’' | '-'))
        || chars
            .windows(2)
            .any(|c| c[0].is_lowercase() && c[1].is_uppercase())
}

/// The language of one piece of text. `surrounding` is the language of the text around it.
pub fn language_of(
    text: &str,
    fallback: &str,
    previous: Option<&str>,
    surrounding: Option<&str>,
    languages: &mut impl Languages,
) -> String {
    let surrounding = surrounding.map(|language| Decision {
        language: language.to_owned(),
        unexplained: false,
    });
    decide(text, fallback, previous, surrounding.as_ref(), languages).language
}

/// The language of one piece of text, and whether an installed language explains it at all.
/// `surrounding` is what was decided about the text around it.
pub fn decide(
    text: &str,
    fallback: &str,
    previous: Option<&str>,
    surrounding: Option<&Decision>,
    languages: &mut impl Languages,
) -> Decision {
    let hints = Hints {
        fallback: fallback.to_owned(),
        previous: previous.map(str::to_owned),
        surrounding: surrounding.map(|s| s.language.clone()),
        detected: languages.detect(text),
    };
    let mut evidence: Vec<(String, Evidence)> = hints
        .candidates()
        .into_iter()
        .filter_map(|id| {
            let e = languages.evidence(&id, text)?;
            Some((id, e))
        })
        .collect();
    let english = languages.english(text);
    let in_unexplained_text = surrounding.is_some_and(|s| s.unexplained);
    let explained = explained(english, &evidence);
    // Worked out before the other languages are asked: when English or a candidate accounts for
    // the text, there is no reason to load them.
    let may_be_unexplained = unexplained(english, &evidence, in_unexplained_text)
        && unexplained(
            languages.english(&without_code(text)),
            &evidence,
            in_unexplained_text,
        );
    let mut others: Vec<(String, Evidence)> = Vec::new();
    if !explained || may_be_unexplained {
        for id in languages.installed() {
            if id == ENGLISH || evidence.iter().any(|(asked, _)| *asked == id) {
                continue;
            }
            if let Some(e) = languages.evidence(&id, text) {
                others.push((id, e));
                // Nothing can account for the text better than a language that knows it all.
                if e.unknown == 0 && accounts_for(e) {
                    break;
                }
            }
        }
    }
    let unexplained = may_be_unexplained && none_explains(&others);
    if !explained {
        let best = others
            .into_iter()
            .filter(|(_, e)| accounts_for(*e))
            .min_by_key(|(_, e)| e.unknown);
        evidence.extend(best);
    }
    Decision {
        language: choose(&hints, word_count(text), english, &evidence),
        unexplained,
    }
}

/// The languages of a whole text, sentence by sentence.
///
/// Each paragraph is decided first, as one piece, with `previous` (the language the field or
/// document had before). A sentence is then decided by its own words, with the language of its
/// paragraph among the candidates.
pub fn languages_of(
    text: &str,
    fallback: &str,
    previous: Option<&str>,
    languages: &mut impl Languages,
) -> Vec<Run> {
    let all = sentences(text);
    let mut chosen: Vec<Decision> = Vec::with_capacity(all.len());
    let mut i = 0;
    while i < all.len() {
        let paragraph = all[i].paragraph;
        let count = all[i..]
            .iter()
            .take_while(|s| s.paragraph == paragraph)
            .count();
        let whole = Sentence {
            start: all[i].start,
            end: all[i + count - 1].end,
            paragraph,
        };
        let of_paragraph = decide(&whole.of(text), fallback, previous, None, languages);
        if count == 1 {
            chosen.push(of_paragraph);
        } else {
            for sentence in &all[i..i + count] {
                chosen.push(decide(
                    &sentence.of(text),
                    fallback,
                    None,
                    Some(&of_paragraph),
                    languages,
                ));
            }
        }
        i += count;
    }
    runs(text.chars().count(), &all, &chosen)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spell::FstDictionary;

    fn hints(fallback: &str, detected: &[(&str, f32)]) -> Hints {
        Hints {
            fallback: fallback.to_owned(),
            detected: detected
                .iter()
                .map(|(language, confidence)| Detected {
                    language: (*language).to_owned(),
                    confidence: *confidence,
                })
                .collect(),
            ..Hints::default()
        }
    }

    fn e(words: usize, unknown: usize) -> Evidence {
        Evidence {
            words,
            unknown,
            only_diacritics_missing: false,
            ..Evidence::default()
        }
    }

    fn ev(list: &[(&str, Evidence)]) -> Vec<(String, Evidence)> {
        list.iter().map(|(id, e)| ((*id).to_owned(), *e)).collect()
    }

    #[test]
    fn counts_words_not_numbers() {
        assert_eq!(word_count("Dnes o 5. hodine – 3 ľudia."), 4);
    }

    #[test]
    fn recognized_is_the_surest_plugin_that_is_sure_enough() {
        assert_eq!(hints("sk", &[("de", 0.4)]).recognized(), None);
        assert_eq!(
            hints("sk", &[("de", 0.6), ("sk", 0.9), ("nl", 0.85)]).recognized(),
            Some("sk")
        );
    }

    #[test]
    fn candidates_are_fallback_surroundings_and_recognized_plugins_only() {
        let mut h = hints("sk", &[("de", 0.9), ("nl", 0.2), ("sk", 0.6)]);
        h.surrounding = Some("en".into());
        h.previous = Some("cs".into());
        assert_eq!(h.candidates(), ["sk", "cs", "de"]);
        assert!(hints("en", &[]).candidates().is_empty());
    }

    #[test]
    fn a_recognized_text_is_in_the_plugins_language() {
        let h = hints("en", &[("sk", 0.9)]);
        assert_eq!(choose(&h, 12, e(12, 9), &ev(&[("sk", e(12, 1))])), "sk");
    }

    #[test]
    fn a_plugin_that_is_wrong_about_a_text_is_overruled_by_its_words() {
        // The plugin says Slovak, but knows none of the words and English knows them all.
        let h = hints("sk", &[("sk", 0.6)]);
        assert_eq!(choose(&h, 4, e(4, 0), &ev(&[("sk", e(4, 4))])), "en");
        // Another candidate knows them better than English does.
        let h = hints("sk", &[("sk", 0.6), ("de", 0.6)]);
        assert_eq!(
            choose(&h, 6, e(6, 3), &ev(&[("sk", e(6, 5)), ("de", e(6, 0))])),
            "de"
        );
    }

    #[test]
    fn short_english_in_a_slovak_field_is_english() {
        // "I agree": Slovak knows neither word... one unknown word would be a typo.
        let h = hints("sk", &[]);
        assert_eq!(choose(&h, 2, e(2, 0), &ev(&[("sk", e(2, 2))])), "en");
        assert_eq!(choose(&h, 2, e(2, 0), &ev(&[("sk", e(2, 1))])), "en");
    }

    #[test]
    fn short_english_with_a_typo_in_a_slovak_field_is_english() {
        // Slovak knows "As", "I", "the" and "PR", which is most of the words.
        let text = "As requested I have rewriten the PR.";
        let english = english_evidence(text, &*crate::spell::FstDictionary::curated());
        assert_eq!(english, e(7, 1));
        let h = hints("sk", &[]);
        assert_eq!(choose(&h, 7, english, &ev(&[("sk", e(7, 3))])), "en");
        // The same where the language is not the one to assume but the one of the field so far.
        let mut h = hints("de", &[]);
        h.previous = Some("sk".into());
        assert_eq!(choose(&h, 7, english, &ev(&[("sk", e(7, 3))])), "en");
    }

    #[test]
    fn slovak_with_english_words_stays_slovak() {
        let h = hints("sk", &[]);
        // A Slovak note full of English names: English misses one word, Slovak two.
        assert_eq!(choose(&h, 6, e(6, 1), &ev(&[("sk", e(6, 2))])), "sk");
        // English misses two, so they are hardly typos.
        assert_eq!(choose(&h, 9, e(9, 2), &ev(&[("sk", e(9, 4))])), "sk");
        // Everything Slovak misses is its own, written without diacritics.
        let sk = Evidence {
            only_diacritics_missing: true,
            ..e(7, 3)
        };
        assert_eq!(choose(&h, 7, e(7, 1), &ev(&[("sk", sk)])), "sk");
    }

    #[test]
    fn short_slovak_stays_slovak() {
        let h = hints("sk", &[]);
        // English knows none of it.
        assert_eq!(choose(&h, 3, e(3, 3), &ev(&[("sk", e(3, 0))])), "sk");
        // One typo, English does not know the words either.
        assert_eq!(choose(&h, 3, e(3, 2), &ev(&[("sk", e(3, 1))])), "sk");
    }

    #[test]
    fn missing_diacritics_do_not_make_a_text_english() {
        // "Dam to": English knows both words, Slovak misses only the accent of one.
        let h = hints("sk", &[]);
        let sk = Evidence {
            words: 2,
            unknown: 1,
            only_diacritics_missing: true,
            ..Evidence::default()
        };
        assert_eq!(choose(&h, 2, e(2, 0), &ev(&[("sk", sk)])), "sk");
    }

    #[test]
    fn english_fallback_needs_english_not_to_know_the_words() {
        let h = hints("en", &[]);
        // German knows the words of a simple English sentence too.
        assert_eq!(choose(&h, 5, e(5, 0), &ev(&[("de", e(5, 0))])), "en");
        // English knows few, the other language most.
        assert_eq!(choose(&h, 5, e(5, 4), &ev(&[("sk", e(5, 0))])), "sk");
        // Nobody was asked.
        assert_eq!(choose(&h, 5, e(5, 4), &[]), "en");
    }

    #[test]
    fn a_long_text_no_plugin_recognized_is_english_unless_its_words_say_otherwise() {
        let h = hints("sk", &[]);
        assert_eq!(choose(&h, 12, e(12, 1), &ev(&[("sk", e(12, 10))])), "en");
        assert_eq!(choose(&h, 12, e(12, 10), &ev(&[("sk", e(12, 1))])), "sk");
    }

    #[test]
    fn the_previous_language_is_kept_for_a_short_text_but_english_is_not() {
        let mut h = hints("sk", &[]);
        h.previous = Some("de".into());
        let both = ev(&[("sk", e(3, 2)), ("de", e(3, 0))]);
        assert_eq!(choose(&h, 3, e(3, 3), &both), "de");
        // German does not know the words: back to the fallback.
        let both = ev(&[("sk", e(3, 0)), ("de", e(3, 3))]);
        assert_eq!(choose(&h, 3, e(3, 3), &both), "sk");
        h.previous = Some("en".into());
        assert_eq!(choose(&h, 3, e(3, 3), &ev(&[("sk", e(3, 0))])), "sk");
    }

    #[test]
    fn a_fallback_that_cannot_be_asked_is_trusted() {
        assert_eq!(choose(&hints("sk", &[]), 3, e(3, 3), &[]), "sk");
    }

    fn split(text: &str) -> Vec<(String, usize)> {
        sentences(text)
            .iter()
            .map(|s| (s.of(text), s.paragraph))
            .collect()
    }

    fn s(text: &str, paragraph: usize) -> (String, usize) {
        (text.to_owned(), paragraph)
    }

    #[test]
    fn splits_sentences_and_paragraphs() {
        assert_eq!(
            split("Prvá veta. Druhá veta!  \"Tretia?\" Štvrtá…\n\nNový odsek."),
            [
                s("Prvá veta.", 0),
                s("Druhá veta!", 0),
                s("\"Tretia?\"", 0),
                s("Štvrtá…", 0),
                s("Nový odsek.", 1),
            ]
        );
    }

    #[test]
    fn does_not_split_after_numbers_or_before_small_letters() {
        assert_eq!(
            split("Prídem 5. Januára o 10.30 hod. a potom napr. zajtra."),
            [s("Prídem 5. Januára o 10.30 hod. a potom napr. zajtra.", 0)]
        );
    }

    #[test]
    fn a_line_break_inside_a_sentence_is_a_space() {
        assert_eq!(
            split("Toto je dlhá veta, ktorá\npokračuje na Druhom riadku.\nA toto je ďalšia."),
            [
                s("Toto je dlhá veta, ktorá\npokračuje na Druhom riadku.", 0),
                s("A toto je ďalšia.", 0),
            ]
        );
    }

    #[test]
    fn list_items_and_lines_after_a_colon_are_sentences() {
        assert_eq!(
            split("Treba kúpiť:\n- chlieb\n- mlieko\n1. vajcia\n---\n\n42\n\nKoniec"),
            [
                s("Treba kúpiť:", 0),
                s("- chlieb", 0),
                s("- mlieko", 0),
                s("1. vajcia", 0),
                s("Koniec", 1),
            ]
        );
    }

    #[test]
    fn offsets_are_in_characters() {
        let text = "Ďakujem veľmi. Čau!";
        let all = sentences(text);
        assert_eq!((all[1].start, all[1].end), (15, 19));
        assert!(sentences("").is_empty() && sentences(" \n 12 \n").is_empty());
    }

    #[test]
    fn runs_cover_the_text_and_join_neighbours() {
        let text = "Ahoj Peter. Hello John. How are you?\n\nDobre.";
        let all = sentences(text);
        let languages = ["sk", "en", "en", "sk"].map(|language| Decision {
            language: language.into(),
            unexplained: false,
        });
        let r = runs(text.chars().count(), &all, &languages);
        assert_eq!(
            r,
            [
                Run {
                    start: 0,
                    end: 12,
                    language: "sk".into(),
                    unexplained: false
                },
                Run {
                    start: 12,
                    end: 38,
                    language: "en".into(),
                    unexplained: false
                },
                Run {
                    start: 38,
                    end: 44,
                    language: "sk".into(),
                    unexplained: false
                },
            ]
        );
        assert!(runs(3, &[], &[]).is_empty());
    }

    #[test]
    fn a_word_is_accepted_when_another_language_knows_it() {
        let de: &[(usize, usize)] = &[(0, 4)];
        let en: &[(usize, usize)] = &[(10, 14)];
        assert!(known_to_another((0, 4), &[de, en]));
        assert!(!known_to_another((0, 4), &[de]));
        assert!(!known_to_another((0, 4), &[]));
        // Languages split words differently; a word that overlaps an unknown one is unknown.
        assert!(!known_to_another((2, 6), &[de]));
    }

    #[test]
    fn the_setting_is_written_in_kebab_case() {
        assert_eq!(
            serde_json::to_string(&OtherLanguageText::AcceptWords).unwrap(),
            "\"accept-words\""
        );
        assert_eq!(OtherLanguageText::default(), OtherLanguageText::Check);
    }

    #[test]
    fn a_text_is_explained_when_a_language_that_was_asked_accounts_for_it() {
        // English knows most of the words.
        assert!(explained(e(4, 1), &[]));
        // No words at all: nothing to ask about.
        assert!(explained(e(0, 0), &[]));
        // A candidate knows most of them, or misses only diacritics.
        assert!(explained(e(4, 4), &ev(&[("sk", e(4, 1))])));
        let no_diacritics = Evidence {
            words: 4,
            unknown: 3,
            only_diacritics_missing: true,
            ..Evidence::default()
        };
        assert!(explained(e(4, 4), &ev(&[("sk", no_diacritics)])));
        // Nobody does.
        assert!(!explained(e(4, 3), &ev(&[("de", e(4, 4))])));
        assert!(!explained(e(4, 2), &[]));
    }

    #[test]
    fn english_words_can_come_from_a_list() {
        let (words, unknown) = english_unknown_words_by("The quick xyzq fox.", |word| {
            ["the", "quick", "fox"]
                .contains(&word.iter().collect::<String>().to_lowercase().as_str())
        });
        assert_eq!((words, unknown), (4, vec![(10, 14)]));
    }

    /// Slovak knows words with Slovak letters and a few more, German words from a short list,
    /// English the rest.
    struct Fake {
        asked: Vec<(String, String)>,
        /// Whether the host lets every installed language be asked.
        all: bool,
    }

    const SLOVAK: &[&str] = &[
        "ahoj", "ako", "sa", "dnes", "dobre", "som", "bol", "v", "meste",
    ];
    const GERMAN: &[&str] = &["guten", "morgen", "wie", "geht", "es", "dir", "heute"];

    fn words(text: &str) -> Vec<String> {
        text.split(|c: char| !c.is_alphabetic())
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect()
    }

    fn count(text: &str, knows: impl Fn(&str) -> bool) -> Evidence {
        let w = words(text);
        Evidence {
            words: w.len(),
            unknown: w.iter().filter(|w| !knows(w)).count(),
            only_diacritics_missing: false,
            ..Evidence::default()
        }
    }

    impl Languages for Fake {
        fn detect(&mut self, text: &str) -> Vec<Detected> {
            let german = count(text, |w| GERMAN.contains(&w));
            if german.words >= 3 && german.unknown == 0 {
                vec![Detected {
                    language: "de".into(),
                    confidence: 0.9,
                }]
            } else {
                Vec::new()
            }
        }
        fn evidence(&mut self, language: &str, text: &str) -> Option<Evidence> {
            self.asked.push((language.to_owned(), text.to_owned()));
            match language {
                "sk" => Some(count(text, |w| !w.is_ascii() || SLOVAK.contains(&w))),
                "de" => Some(count(text, |w| GERMAN.contains(&w))),
                _ => None,
            }
        }
        fn english(&mut self, text: &str) -> Evidence {
            count(text, |w| {
                w.is_ascii() && !SLOVAK.contains(&w) && !GERMAN.contains(&w)
            })
        }
        fn installed(&mut self) -> Vec<String> {
            if self.all {
                vec!["sk".to_owned(), "de".to_owned()]
            } else {
                Vec::new()
            }
        }
    }

    #[test]
    fn the_other_installed_languages_are_asked_about_a_text_nothing_explains() {
        // A short Slovak text where English is assumed: no plugin recognizes it, so Slovak is
        // not a candidate.
        let text = "Ahoj, ako sa máš?";
        let mut fake = Fake {
            asked: Vec::new(),
            all: false,
        };
        assert_eq!(language_of(text, "en", None, None, &mut fake), "en");
        assert!(fake.asked.is_empty());

        fake.all = true;
        assert_eq!(language_of(text, "en", None, None, &mut fake), "sk");
        // One unknown word of three is a typo.
        assert_eq!(
            language_of("Ahoj, ako xyzq?", "en", None, None, &mut fake),
            "sk"
        );
        // More than that is not enough, nor is one of two.
        assert_eq!(
            language_of("Ahoj, qwrt xyzq?", "en", None, None, &mut fake),
            "en"
        );
        assert_eq!(language_of("Ahoj xyzq", "en", None, None, &mut fake), "en");
        assert!(accounts_for(e(3, 1)) && !accounts_for(e(2, 1)) && !accounts_for(e(9, 2)));
        // English text is explained by English: nobody else is asked.
        fake.asked.clear();
        let english = "This is fine.";
        assert_eq!(language_of(english, "en", None, None, &mut fake), "en");
        assert!(fake.asked.is_empty());
    }

    #[test]
    fn a_text_is_decided_sentence_by_sentence() {
        let text = "Ahoj, ako sa dnes máš? This is an English sentence here. Dobre som bol v \
                    meste.\n\nGuten Morgen, wie geht es dir heute?";
        let mut fake = Fake {
            asked: Vec::new(),
            all: false,
        };
        let languages: Vec<(String, String)> = languages_of(text, "sk", None, &mut fake)
            .into_iter()
            .map(|r| {
                let piece: String = text.chars().skip(r.start).take(r.end - r.start).collect();
                (r.language, piece.trim().to_owned())
            })
            .collect();
        assert_eq!(
            languages,
            [
                ("sk".to_owned(), "Ahoj, ako sa dnes máš?".to_owned()),
                (
                    "en".to_owned(),
                    "This is an English sentence here.".to_owned()
                ),
                ("sk".to_owned(), "Dobre som bol v meste.".to_owned()),
                (
                    "de".to_owned(),
                    "Guten Morgen, wie geht es dir heute?".to_owned()
                ),
            ]
        );
        // German is asked only about the text its plugin recognized.
        assert!(
            fake.asked
                .iter()
                .filter(|(language, _)| language == "de")
                .all(|(_, text)| text.starts_with("Guten"))
        );
    }

    /// What English makes of a text with this many words it does not know and it knows.
    fn foreign(unknown: usize, known: usize) -> Evidence {
        e(unknown + known, unknown)
    }

    #[test]
    fn a_text_is_unexplained_when_english_misses_half_of_it_and_three_words() {
        assert!(unexplained(foreign(3, 0), &[], false));
        assert!(unexplained(foreign(3, 3), &[], false));
        // Two words, or three of seven: a name, typos.
        assert!(!unexplained(foreign(2, 0), &[], false));
        assert!(!unexplained(foreign(3, 4), &[], false));
        // From ten words on two fifths are enough.
        assert!(unexplained(foreign(4, 6), &[], false));
        assert!(!unexplained(foreign(4, 7), &[], false));
        // A short sentence follows the paragraph, unless English knows most of it.
        assert!(unexplained(foreign(1, 1), &[], true));
        assert!(!unexplained(foreign(1, 2), &[], true));
        assert!(!unexplained(foreign(0, 0), &[], true));
    }

    #[test]
    fn a_text_in_another_script_has_no_words_to_tell_by() {
        let dictionary = FstDictionary::curated();
        for text in [
            "Това е първото изречение тук.",
            "Αυτή είναι η πρώτη πρόταση εδώ.",
        ] {
            let english = english_evidence(text, &*dictionary);
            assert_eq!(english.words, 0, "{text}");
            assert!(!unexplained(english, &[], false));
        }
        let latin = english_evidence("Đây là câu đầu tiên.", &*dictionary);
        assert!(unexplained(latin, &[], false));
    }

    #[test]
    fn an_installed_language_explains_a_text_also_without_diacritics() {
        assert!(unexplained(foreign(6, 0), &ev(&[("sk", e(6, 5))]), false));
        assert!(!unexplained(foreign(6, 0), &ev(&[("sk", e(6, 2))]), false));
        let without = Evidence {
            diacritics_missing: 4,
            ..e(6, 5)
        };
        assert!(!unexplained(foreign(6, 0), &ev(&[("sk", without)]), false));
        // One of several is enough.
        let both = ev(&[("de", e(6, 6)), ("sk", without)]);
        assert!(!unexplained(foreign(6, 0), &both, false));
    }

    #[test]
    fn code_is_left_out_and_offsets_stay() {
        let text = "Run `cargo_x` with --no-dflt, see src/lib.rs or fooBar(x); it's a well-known (old) trick.";
        let left = without_code(text);
        assert_eq!(left.chars().count(), text.chars().count());
        assert_eq!(
            left.split_whitespace().collect::<Vec<_>>().join(" "),
            "Run with see or it's a well-known (old) trick."
        );
        assert_eq!(without_code("Čau,\n  svet  "), "Čau,\n  svet  ");
    }

    #[test]
    fn a_text_in_a_language_nobody_has_is_one_unexplained_run() {
        // Fake English knows every ASCII word, so every word of the text has a letter of its own.
        let text = "Đây là câu đầu tiên. Vâng, đúng. This is English.";
        let mut fake = Fake {
            asked: Vec::new(),
            all: true,
        };
        // Fake Slovak claims every word that is not ASCII; leave it out here.
        struct NoSlovak<'a>(&'a mut Fake);
        impl Languages for NoSlovak<'_> {
            fn detect(&mut self, text: &str) -> Vec<Detected> {
                self.0.detect(text)
            }
            fn evidence(&mut self, language: &str, text: &str) -> Option<Evidence> {
                (language == "de").then(|| self.0.evidence("de", text))?
            }
            fn english(&mut self, text: &str) -> Evidence {
                self.0.english(text)
            }
            fn installed(&mut self) -> Vec<String> {
                vec!["de".to_owned()]
            }
        }
        let found = languages_of(text, ENGLISH, None, &mut NoSlovak(&mut fake));
        let split = text.chars().take_while(|c| *c != 'T').count();
        assert_eq!(
            found
                .iter()
                .map(|r| (r.start, r.end, r.language.as_str(), r.unexplained))
                .collect::<Vec<_>>(),
            [
                (0, split, "en", true),
                (split, text.chars().count(), "en", false)
            ]
        );
        // With Slovak installed (which claims these words) the text is explained.
        assert!(
            languages_of(text, ENGLISH, None, &mut fake)
                .iter()
                .all(|r| !r.unexplained)
        );
    }

    #[test]
    fn a_linter_skips_the_words_of_paragraphs_in_other_languages() {
        use crate::parsers::Markdown;
        use crate::spell::FstDictionary;

        let text = "# Kde je?\n\nIt is *here*, `code`.\n\nTu je. And here.\n\nRien du tout.";
        let dictionary = FstDictionary::curated();
        let document = Document::new(text, &Markdown::default(), &dictionary);
        let at = |needle: &str| text[..text.find(needle).unwrap()].chars().count();
        let run = |start, end, language: &str, unexplained| Run {
            start,
            end,
            language: language.to_owned(),
            unexplained,
        };
        let length = text.chars().count();
        let runs = [
            run(0, at("It is"), "sk", false),
            run(at("It is"), at("Tu je"), "en", false),
            run(at("Tu je"), at("And"), "sk", false),
            run(at("And"), at("Rien"), "en", false),
            run(at("Rien"), length, "en", true),
        ];
        let others = |language| words_of_others(document.get_tokens(), &runs, language);

        // A paragraph in both languages stays whole for both, and markup stays for everyone.
        assert_eq!(
            without_words(document.get_source(), &others("sk")),
            "# Kde je?\n\n·· ·· *····*, `code`.\n\nTu je. And here.\n\n···· ·· ····."
        );
        assert_eq!(
            without_words(document.get_source(), &others("en")),
            "# ··· ··?\n\nIt is *here*, `code`.\n\nTu je. And here.\n\n···· ·· ····."
        );

        let english = document_without_words(&document, &others("en"), &dictionary);
        assert_eq!(english.get_source(), document.get_source());
        let words: Vec<String> = english
            .get_tokens()
            .iter()
            .filter(|token| token.kind.is_word())
            .map(|token| english.get_span_content_str(&token.span))
            .collect();
        assert_eq!(words, ["It", "is", "here", "Tu", "je", "And", "here"]);
    }
}
