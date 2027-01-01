//! The installed language plugins as [`language_choice`] asks them, for hosts that decide the
//! language of a text themselves (`harper-ls`, `harper-cli`).

use std::collections::HashMap;

use harper_core::language_choice::{Detected, Evidence, Languages, english_evidence};
use harper_core::spell::Dictionary;
use harper_core::{Token, TokenKind};

use crate::{LoadedPlugin, english_ratio};

/// [`Languages`] over loaded plugins. A plugin that fails to answer is left out.
pub struct PluginLanguages<'a, D: Dictionary> {
    /// The installed plugins by language id.
    pub plugins: Vec<(String, &'a LoadedPlugin)>,
    /// The dictionary English text is checked with, user words included.
    pub english: &'a D,
    /// The user's own words per language id; they are not unknown words of that language.
    pub user_words: &'a HashMap<String, Vec<String>>,
}

impl<D: Dictionary> Languages for PluginLanguages<'_, D> {
    fn detect(&mut self, text: &str) -> Vec<Detected> {
        // The same for every plugin, so it is worked out once.
        let ratio = english_ratio(text);
        self.plugins
            .iter()
            .filter_map(|(language, plugin)| {
                let confidence = plugin.detect_with_ratio(text, ratio).ok().flatten()?;
                Some(Detected {
                    language: language.clone(),
                    confidence,
                })
            })
            .collect()
    }

    fn evidence(&mut self, language: &str, text: &str) -> Option<Evidence> {
        let (_, plugin) = self.plugins.iter().find(|(id, _)| id == language)?;
        let words = self.user_words.get(language).map(Vec::as_slice);
        let answer = plugin.unknown_words(text, words).ok()?;
        Some(Evidence::from(&answer))
    }

    fn english(&mut self, text: &str) -> Evidence {
        english_evidence(text, self.english)
    }

    fn installed(&mut self) -> Vec<String> {
        self.plugins.iter().map(|(id, _)| id.clone()).collect()
    }
}

/// The text of a document that says which language it is in: the characters of its tokens,
/// without code, addresses and markup. Everything else becomes a space, line breaks stay, so
/// character offsets are those of `source`.
pub fn prose_of(source: &[char], tokens: &[Token]) -> String {
    let mut out: Vec<char> = source
        .iter()
        .map(|&c| if c == '\n' { '\n' } else { ' ' })
        .collect();
    for token in tokens {
        if matches!(
            token.kind,
            TokenKind::Unlintable | TokenKind::Url | TokenKind::EmailAddress | TokenKind::Hostname
        ) {
            continue;
        }
        if let Some(chars) = source.get(token.span.start..token.span.end) {
            out[token.span.start..token.span.end].copy_from_slice(chars);
        }
    }
    out.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use harper_core::Document;
    use harper_core::parsers::Markdown;
    use harper_core::spell::FstDictionary;

    use super::prose_of;

    #[test]
    fn prose_leaves_out_code_and_addresses_and_keeps_offsets() {
        let text = "Pozri `let x` na https://example.com/a\n\n```\nfoo bar\n```\nDík.";
        let document = Document::new(text, &Markdown::default(), &FstDictionary::curated());
        let prose = prose_of(document.get_source(), document.get_tokens());

        assert_eq!(prose.chars().count(), text.chars().count());
        assert_eq!(
            prose.split_whitespace().collect::<Vec<_>>(),
            ["Pozri", "na", "Dík."]
        );
        assert_eq!(prose.matches('\n').count(), text.matches('\n').count());
    }
}
