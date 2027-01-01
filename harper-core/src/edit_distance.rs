// Computes the Levenshtein edit distance between two patterns.
// This is accomplished via a memory-optimized Wagner-Fischer algorithm
//
// This variant avoids allocation if you already have buffers.
#[inline]
pub fn edit_distance_min_alloc(
    source: &[char],
    target: &[char],
    previous_row: &mut Vec<u8>,
    current_row: &mut Vec<u8>,
) -> u8 {
    if cfg!(debug_assertions) {
        assert!(source.len() <= 255 && target.len() <= 255);
    }

    let row_width = source.len();
    let col_height = target.len();

    previous_row.clear();
    previous_row.extend(0u8..=row_width as u8);
    // Alright if not zeroed, since we overwrite it anyway.
    current_row.resize(row_width + 1, 0);

    for j in 1..=col_height {
        current_row[0] = j as u8;

        for i in 1..=row_width {
            let cost = if source[i - 1] == target[j - 1] { 0 } else { 1 };

            current_row[i] = (previous_row[i] + 1)
                .min(current_row[i - 1] + 1)
                .min(previous_row[i - 1] + cost);
        }

        std::mem::swap(previous_row, current_row);
    }

    previous_row[row_width]
}

pub fn edit_distance(source: &[char], target: &[char]) -> u8 {
    edit_distance_min_alloc(source, target, &mut Vec::new(), &mut Vec::new())
}

/// Computes the edit distance between one pattern and many words, where swapping two neighboring
/// characters is a single edit (optimal string alignment).
///
/// This is the metric of the automata [`FstDictionary`](crate::spell::FstDictionary) searches with.
/// It is Hyyrö's bit-parallel algorithm: a [`Column`] of the distance matrix fits in a few machine
/// words, so it takes a handful of instructions to add a character to the word.
pub(crate) struct TranspositionPattern {
    len: u8,
    /// For each character of the pattern, a bit for every position it occurs at.
    ascii_positions: [u64; 128],
    other_positions: Vec<(char, u64)>,
}

impl TranspositionPattern {
    /// The longest supported pattern, one bit per character.
    pub const MAX_LEN: usize = u64::BITS as usize;

    /// Returns `None` if the pattern is empty or longer than [`Self::MAX_LEN`].
    pub fn new(pattern: &[char]) -> Option<Self> {
        if pattern.is_empty() || pattern.len() > Self::MAX_LEN {
            return None;
        }

        let mut ascii_positions = [0; 128];
        let mut other_positions: Vec<(char, u64)> = Vec::new();

        for (i, &c) in pattern.iter().enumerate() {
            let bit = 1 << i;
            if c.is_ascii() {
                ascii_positions[c as usize] |= bit;
            } else if let Some((_, bits)) = other_positions.iter_mut().find(|(o, _)| *o == c) {
                *bits |= bit;
            } else {
                other_positions.push((c, bit));
            }
        }

        Some(Self {
            len: pattern.len() as u8,
            ascii_positions,
            other_positions,
        })
    }

    fn positions_of(&self, c: char) -> u64 {
        if c.is_ascii() {
            self.ascii_positions[c as usize]
        } else {
            self.other_positions
                .iter()
                .find(|(o, _)| *o == c)
                .map_or(0, |(_, bits)| *bits)
        }
    }

    /// The column before the first character of the word.
    pub fn start(&self) -> Column {
        Column {
            vertical_positive: u64::MAX,
            vertical_negative: 0,
            diagonal_zero: 0,
            previous_positions: 0,
            first: 0,
            distance: self.len as usize,
        }
    }

    /// The column after one more character of the word.
    pub fn step(&self, column: &Column, c: char) -> Column {
        let last_bit = 1u64 << (self.len - 1);
        let positions = self.positions_of(c);
        let Column {
            vertical_positive,
            vertical_negative,
            ..
        } = *column;

        let transposed = ((!column.diagonal_zero & positions) << 1) & column.previous_positions;
        let diagonal_zero = ((positions & vertical_positive).wrapping_add(vertical_positive)
            ^ vertical_positive)
            | positions
            | vertical_negative
            | transposed;

        let horizontal_positive = vertical_negative | !(diagonal_zero | vertical_positive);
        let horizontal_negative = diagonal_zero & vertical_positive;

        let distance = column.distance + usize::from(horizontal_positive & last_bit != 0)
            - usize::from(horizontal_negative & last_bit != 0);

        let horizontal_positive = (horizontal_positive << 1) | 1;
        let horizontal_negative = horizontal_negative << 1;

        Column {
            vertical_positive: horizontal_negative | !(diagonal_zero | horizontal_positive),
            vertical_negative: horizontal_positive & diagonal_zero,
            diagonal_zero,
            previous_positions: positions,
            first: column.first + 1,
            distance,
        }
    }

    /// Whether the word can still end within `max_distance` of the pattern, now or with more
    /// characters. The smallest distance in a column never decreases with another character.
    pub fn can_reach(&self, column: &Column, max_distance: usize) -> bool {
        let mut value = column.first;
        if value <= max_distance {
            return true;
        }
        for i in 0..self.len {
            value += (column.vertical_positive >> i & 1) as usize;
            value -= (column.vertical_negative >> i & 1) as usize;
            if value <= max_distance {
                return true;
            }
        }
        false
    }
}

/// A column of the distance matrix: the distances between the word so far and every beginning of the
/// pattern. Each bit is a row. `vertical_*` tell whether the distance grows or shrinks from the row
/// above, `diagonal_zero` whether it equals the one diagonally before.
#[derive(Clone, Copy)]
pub(crate) struct Column {
    vertical_positive: u64,
    vertical_negative: u64,
    diagonal_zero: u64,
    previous_positions: u64,
    /// The distance in the row above the first bit, which is the length of the word so far.
    first: usize,
    distance: usize,
}

impl Column {
    /// The distance between the word so far and the whole pattern.
    pub fn distance(&self) -> usize {
        self.distance
    }
}

#[cfg(test)]
mod tests {
    use super::{TranspositionPattern, edit_distance};
    use levenshtein_automata::{Distance, LevenshteinAutomatonBuilder};

    fn distance(pattern: &TranspositionPattern, word: &[char]) -> usize {
        word.iter()
            .fold(pattern.start(), |column, c| pattern.step(&column, *c))
            .distance()
    }

    /// Every word of up to `max_len` characters over `alphabet`.
    fn all_words(alphabet: &[char], max_len: usize) -> Vec<Vec<char>> {
        let mut words = vec![vec![]];
        let mut start = 0;
        for _ in 0..max_len {
            let end = words.len();
            for i in start..end {
                for &c in alphabet {
                    let mut word = words[i].clone();
                    word.push(c);
                    words.push(word);
                }
            }
            start = end;
        }
        words
    }

    #[test]
    fn transposition_pattern_agrees_with_the_automaton() {
        const MAX_DISTANCE: u8 = 3;
        let builder = LevenshteinAutomatonBuilder::new(MAX_DISTANCE, true);
        let words = all_words(&['a', 'b', 'č'], 5);

        for query in words.iter().filter(|w| !w.is_empty()) {
            let pattern = TranspositionPattern::new(query).unwrap();
            let dfa = builder.build_dfa(&query.iter().collect::<String>());

            for word in &words {
                let expected = match dfa.eval(word.iter().collect::<String>()) {
                    Distance::Exact(d) => Some(d as usize),
                    Distance::AtLeast(_) => None,
                };
                let actual = Some(distance(&pattern, word)).filter(|d| *d <= MAX_DISTANCE as usize);
                assert_eq!(actual, expected, "{query:?} {word:?}");
            }
        }
    }

    #[test]
    fn transposition_pattern_length_limits() {
        assert!(TranspositionPattern::new(&[]).is_none());
        assert!(TranspositionPattern::new(&['a'; 65]).is_none());

        let pattern = TranspositionPattern::new(&['a'; 64]).unwrap();
        assert_eq!(distance(&pattern, &['a'; 64]), 0);
        assert_eq!(distance(&pattern, &['a'; 60]), 4);
        assert_eq!(distance(&pattern, &['a'; 70]), 6);
        assert_eq!(distance(&pattern, &[]), 64);
    }

    fn assert_edit_dist(source: &str, target: &str, expected: u8) {
        let source: Vec<_> = source.chars().collect();
        let target: Vec<_> = target.chars().collect();

        let dist = edit_distance(&source, &target);
        assert_eq!(dist, expected)
    }

    #[test]
    fn simple_edit_distance_1() {
        assert_edit_dist("kitten", "sitting", 3)
    }

    #[test]
    fn simple_edit_distance_2() {
        assert_edit_dist("saturday", "sunday", 3)
    }

    #[test]
    fn one_edit_distance() {
        let source: Vec<_> = "hello".chars().collect();
        let target: Vec<_> = "hellos".chars().collect();
        assert_eq!(edit_distance(&source, &target), 1);

        let target: Vec<_> = "hell".chars().collect();
        assert_eq!(edit_distance(&source, &target), 1);

        let target: Vec<_> = "hell".chars().collect();
        assert_eq!(edit_distance(&source, &target), 1);

        let target: Vec<_> = "hvllo".chars().collect();
        assert_eq!(edit_distance(&source, &target), 1);

        let target: Vec<_> = "Hello".chars().collect();
        assert_eq!(edit_distance(&source, &target), 1);
    }

    #[test]
    fn zero_edit_distance() {
        let source: Vec<_> = "hello".chars().collect();
        let target: Vec<_> = "hello".chars().collect();
        assert_eq!(edit_distance(&source, &target), 0);
    }
}
