use std::collections::BTreeMap;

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
}

/// The envelope returned by `harper_call`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Response<T> {
    Ok(T),
    Err(String),
}
