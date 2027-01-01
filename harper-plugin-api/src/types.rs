use std::collections::BTreeMap;
use unicode_script::{Script, UnicodeScript};

use serde::{Deserialize, Serialize};

/// Rule name → enabled (`None` means "use the plugin's default").
/// Same shape as [`harper_core::linting::FlatConfig`] when serialized.
pub type PluginConfig = BTreeMap<String, Option<bool>>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DialectInfo {
    pub id: String,
    pub name: String,
    /// Other names for the dialect, such as `"de-CH"` or `"Swiss"`; see [`PluginInfo::aliases`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginInfo {
    /// Language code, e.g. `"de"`.
    pub id: String,
    /// Display name in the language itself, e.g. `"Deutsch"`.
    pub name: String,
    pub plugin_version: String,
    pub abi: u32,
    pub harper_core_version: String,
    #[serde(default)]
    pub dialects: Vec<DialectInfo>,
    #[serde(default)]
    pub default_dialect: Option<String>,
    /// Other names people use for the language, such as `"German"`, `"Deutsch"` or `"de-DE"`.
    /// A host accepts them, and the names and aliases of the dialects, wherever a user names a
    /// language, so it needs no list of languages of its own. Matched ignoring case.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
}

impl PluginInfo {
    /// Whether `name` names this plugin's language: its id, its name, an alias, or one of its
    /// dialects (ignoring case).
    pub fn answers_to(&self, name: &str) -> bool {
        let is = |candidate: &String| candidate.eq_ignore_ascii_case(name);
        is(&self.id)
            || is(&self.name)
            || self.aliases.iter().any(is)
            || self.dialect_named(name).is_some()
    }

    /// The dialect `name` names: its id, its name or an alias (ignoring case).
    pub fn dialect_named(&self, name: &str) -> Option<&DialectInfo> {
        let is = |candidate: &String| candidate.eq_ignore_ascii_case(name);
        self.dialects
            .iter()
            .find(|d| is(&d.id) || is(&d.name) || d.aliases.iter().any(is))
    }
}

/// A slice of the text that should be linted on its own, e.g. a code comment.
/// Offsets are in characters of the full text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Region {
    pub start: usize,
    pub end: usize,
    pub format: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LintRequest {
    pub text: String,
    /// `"plain"`, `"markdown"`, `"org"`, `"typst"`, ...
    #[serde(default = "default_format")]
    pub format: String,
    #[serde(default)]
    pub dialect: Option<String>,
    #[serde(default)]
    pub config: Option<PluginConfig>,
    /// When present, only these regions are linted (as `format`), and spans are reported
    /// relative to `text`.
    #[serde(default)]
    pub regions: Option<Vec<Region>>,
    /// The words of the user dictionaries that apply to this text (user, workspace and the
    /// file's own), for this language only.
    #[serde(default)]
    pub user_words: Option<Vec<String>>,
    /// The language of the host's interface as a BCP 47 tag (`"en-GB"`, `"sk"`, `"de-AT"`), so
    /// that a lint message does not sit between an interface in one language and text in another.
    /// A plugin that has its messages in that language (or in its primary subtag, `"en"` for
    /// `"en-GB"`) writes them in it. Without the field, or for a language it does not have, it
    /// keeps writing in the language of the text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_language: Option<String>,
}

fn default_format() -> String {
    "plain".to_owned()
}

impl LintRequest {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            format: default_format(),
            dialect: None,
            config: None,
            regions: None,
            user_words: None,
            message_language: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PluginSuggestion {
    ReplaceWith(String),
    InsertAfter(String),
    Remove,
}

/// A stable lint type, so that `harper_core::Lint` may change without breaking old plugins.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginLint {
    /// Character offsets (not bytes, not UTF-16): `[start, end)`.
    pub span: (usize, usize),
    #[serde(default)]
    pub rule: String,
    /// `LintKind` key such as `"Spelling"`.
    pub kind: String,
    pub message: String,
    #[serde(default)]
    pub suggestions: Vec<PluginSuggestion>,
    #[serde(default)]
    pub priority: u8,
}

/// A word of a text that a language does not know. See [`UnknownWords`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnknownWord {
    /// Character offsets (not bytes, not UTF-16) into the text of the request: `[start, end)`,
    /// as in [`PluginLint::span`].
    pub start: usize,
    pub end: usize,
    /// Whether the word is one of the language, only written without its diacritics ("Dam" for
    /// the Slovak "Dám"). A text written that way is still in the language.
    #[serde(default)]
    pub only_diacritics_missing: bool,
}

/// What a language makes of the words of a text: the answer to [`Request::UnknownWords`].
///
/// A plugin states facts and decides nothing. The host decides from the answers of several
/// languages which one a text is in, whether a sentence is in another language, and whether a
/// word unknown to one language is known to another.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct UnknownWords {
    /// How many words the plugin counts in the text, split as it splits text for linting.
    pub words: usize,
    /// The words its dictionary does not know, in the order of the text.
    pub unknown: Vec<UnknownWord>,
}

impl UnknownWords {
    /// The same answer worked out by a host from a plugin's lints, for a plugin that does not
    /// answer [`Request::UnknownWords`]: every spelling lint is an unknown word, and a word
    /// misses only its diacritics when a suggestion differs from it in nothing else. Words are
    /// counted by whitespace, without numbers and lone punctuation.
    ///
    /// `language_name` is [`PluginInfo::name`], the name of the language in the language itself.
    /// A plugin may leave words in another script alone (a Ukrainian one says nothing about
    /// Latin letters), and no spelling lints would then pass for a text it knows completely. So
    /// when the text has no letter in a script of that name, every word counts as unknown.
    pub fn from_lints(text: &str, lints: &[PluginLint], language_name: &str) -> Self {
        if let Some(foreign) = Self::in_a_foreign_script(text, language_name) {
            return foreign;
        }
        let chars: Vec<char> = text.chars().collect();
        let unknown = lints
            .iter()
            .filter(|lint| lint.kind == "Spelling" || lint.kind == "Typo")
            .map(|lint| {
                let (start, end) = lint.span;
                let word: String = chars[start.min(chars.len())..end.min(chars.len())]
                    .iter()
                    .collect();
                UnknownWord {
                    start,
                    end,
                    only_diacritics_missing: lint.suggestions.iter().any(|s| {
                        matches!(s, PluginSuggestion::ReplaceWith(with)
                            if with != &word && same_without_diacritics(with, &word))
                    }),
                }
            })
            .collect();
        Self {
            words: text
                .split_whitespace()
                .filter(|w| w.chars().any(char::is_alphabetic))
                .count(),
            unknown,
        }
    }

    /// Every word of `text` as unknown, if the text has letters but none in a script that
    /// `language_name` is written in.
    fn in_a_foreign_script(text: &str, language_name: &str) -> Option<Self> {
        let own: Vec<Script> = language_name.chars().filter_map(script_of).collect();
        let foreign = |c: char| script_of(c).is_some_and(|s| !own.contains(&s));
        if own.is_empty()
            || !text.chars().any(foreign)
            || text.chars().any(|c| !foreign(c) && script_of(c).is_some())
        {
            return None;
        }
        let mut unknown = Vec::new();
        let mut start = None;
        for (at, c) in text.chars().chain([' ']).enumerate() {
            match (c.is_whitespace(), start) {
                (false, None) => start = Some((at, c.is_alphabetic())),
                (false, Some((from, _))) if c.is_alphabetic() => start = Some((from, true)),
                (true, Some((from, is_word))) => {
                    if is_word {
                        unknown.push(UnknownWord {
                            start: from,
                            end: at,
                            only_diacritics_missing: false,
                        });
                    }
                    start = None;
                }
                _ => {}
            }
        }
        Some(Self {
            words: unknown.len(),
            unknown,
        })
    }

    /// Whether there are unknown words and each of them misses only its diacritics.
    pub fn only_diacritics_missing(&self) -> bool {
        !self.unknown.is_empty() && self.unknown.iter().all(|w| w.only_diacritics_missing)
    }
}

/// The script a letter belongs to, with the scripts that Chinese, Japanese and Korean mix
/// taken as one. `None` for what is no letter or belongs to no script of its own.
fn script_of(c: char) -> Option<Script> {
    if !c.is_alphabetic() {
        return None;
    }
    match c.script() {
        Script::Common | Script::Inherited | Script::Unknown => None,
        Script::Hiragana | Script::Katakana | Script::Hangul | Script::Bopomofo => {
            Some(Script::Han)
        }
        script => Some(script),
    }
}

/// Whether two words differ only in diacritics and case.
pub fn same_without_diacritics(a: &str, b: &str) -> bool {
    use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};
    let plain = |s: &str| -> String {
        s.nfd()
            .filter(|c| !is_combining_mark(*c))
            .flat_map(char::to_lowercase)
            .collect()
    };
    plain(a) == plain(b)
}

/// A theme under which a host lists a plugin's rules in its settings, like the categories of
/// the English rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleGroup {
    /// The name shown to people.
    pub label: String,
    pub description: String,
    /// Rule names, as they appear in [`PluginConfig`]. Names the plugin does not have are
    /// ignored, and a rule the groups leave out is listed by the host on its own.
    pub rules: Vec<String>,
}

/// The envelope sent to `harper_call`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
pub enum Request {
    Info,
    Lint(LintRequest),
    LintDescriptions,
    DefaultConfig,
    /// See [`LanguagePlugin::rule_groups`](crate::LanguagePlugin::rule_groups).
    RuleGroups,
    /// See [`LanguagePlugin::rule_labels`](crate::LanguagePlugin::rule_labels).
    RuleLabels,
    Detect {
        text: String,
        /// See [`LanguagePlugin::detect`](crate::LanguagePlugin::detect).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        english_ratio: Option<f32>,
    },
    /// See [`LanguagePlugin::words`](crate::LanguagePlugin::words).
    Words {
        offset: usize,
        limit: usize,
    },
    /// See [`LanguagePlugin::unknown_words`](crate::LanguagePlugin::unknown_words).
    UnknownWords {
        text: String,
        /// As in [`LintRequest::user_words`]: words the user added, which the plugin then knows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        user_words: Option<Vec<String>>,
    },
}

/// The envelope returned by `harper_call`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Response<T> {
    Ok(T),
    Err(String),
}
