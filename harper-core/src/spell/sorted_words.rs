use super::CanonicalWordId;
use crate::edit_distance::TranspositionPattern;

/// A sorted list of words that can be searched for the ones close to a pattern.
///
/// Neighbors in a sorted list mostly begin the same way, so every word is stored as what it adds
/// to the word before it. A search does the work for a shared beginning once, and passes over all
/// the words whose beginning is already too far from the pattern.
#[derive(Default)]
pub(super) struct SortedWords {
    entries: Vec<Entry>,
    /// The ends of the words, one after another.
    endings: String,
    longest_len: usize,
}

struct Entry {
    /// The number of characters the word shares with the beginning of the word before it.
    shared: u16,
    /// The number of bytes the rest of the word takes in [`SortedWords::endings`].
    ending: u16,
}

impl SortedWords {
    /// The words have to be sorted.
    pub fn new<'a>(words: impl Iterator<Item = &'a [char]>) -> Self {
        let mut list = Self::default();
        let mut previous: &[char] = &[];

        for word in words {
            list.longest_len = list.longest_len.max(word.len());

            let shared = word
                .iter()
                .zip(previous)
                .take_while(|(a, b)| a == b)
                .count();
            let ending = word[shared..].iter().map(|c| c.len_utf8()).sum::<usize>();

            // Words this long are out of reach of any pattern.
            let (Ok(shared_len), Ok(ending)) = (shared.try_into(), ending.try_into()) else {
                continue;
            };

            list.entries.push(Entry {
                shared: shared_len,
                ending,
            });
            list.endings.extend(&word[shared..]);
            previous = word;
        }

        list.entries.shrink_to_fit();
        list.endings.shrink_to_fit();
        list
    }

    /// The length of the longest word, in characters.
    pub fn longest_len(&self) -> usize {
        self.longest_len
    }

    /// Finds the words within `max_distance` of the pattern, with their distances.
    pub fn search(&self, pattern: &TranspositionPattern, max_distance: u8) -> Vec<(u64, u8)> {
        let max_distance = max_distance as usize;
        let mut matches = Vec::new();

        // The current word and the column of the distance matrix after each of its characters.
        let mut word: Vec<char> = Vec::with_capacity(self.longest_len);
        let mut columns = Vec::with_capacity(self.longest_len + 1);
        columns.push(pattern.start());

        let mut unread = self.endings.as_str();
        // Set while the current word is known to be too far after this many characters.
        let mut too_far_after = None;

        for entry in &self.entries {
            let (ending, rest) = unread.split_at(entry.ending as usize);
            unread = rest;

            let shared = entry.shared as usize;
            if too_far_after.is_some_and(|len| shared >= len) {
                continue;
            }
            too_far_after = None;

            word.truncate(shared);
            columns.truncate(shared + 1);

            for c in ending.chars() {
                let column = pattern.step(&columns[word.len()], c);
                word.push(c);
                columns.push(column);

                if !pattern.can_reach(&column, max_distance) {
                    too_far_after = Some(word.len());
                    break;
                }
            }

            let distance = columns[word.len()].distance();
            if too_far_after.is_none() && distance <= max_distance {
                let id = CanonicalWordId::from_word_chars(&word);
                matches.push((id.into(), distance as u8));
            }
        }

        matches
    }
}

#[cfg(test)]
mod tests {
    use super::SortedWords;
    use crate::{edit_distance::TranspositionPattern, spell::CanonicalWordId};

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn finds_the_words_in_reach() {
        let mut words = [
            "", "a", "ban", "banana", "bananas", "band", "bandana", "čaj", "čaje",
        ]
        .map(chars);
        words.sort_unstable();
        let list = SortedWords::new(words.iter().map(Vec::as_slice));
        assert_eq!(list.longest_len(), 7);

        let find = |pattern: &str, max_distance| {
            let pattern = TranspositionPattern::new(&chars(pattern)).unwrap();
            list.search(&pattern, max_distance)
        };
        let id = |word: &str| CanonicalWordId::from_word_chars(chars(word)).into();

        assert_eq!(find("bnaana", 1), [(id("banana"), 1)]);
        assert_eq!(
            find("banana", 2),
            [(id("banana"), 0), (id("bananas"), 1), (id("bandana"), 1)]
        );
        assert_eq!(find("čja", 1), [(id("čaj"), 1)]);
        assert_eq!(find("x", 1), [(id(""), 1), (id("a"), 1)]);
        assert_eq!(find("banana", 6).len(), words.len());
        assert_eq!(find("zzzzzzzzz", 4), []);
    }

    #[test]
    fn an_empty_list_has_no_matches() {
        let list = SortedWords::new(std::iter::empty());
        let pattern = TranspositionPattern::new(&['a']).unwrap();
        assert_eq!(list.search(&pattern, 4), []);
    }
}
