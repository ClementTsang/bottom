//! Natural string sorting for bottom. Based on <https://github.com/lifthrasiir/rust-natord>.

use core::array;
use std::cmp::Ordering;

/// A single token.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Token<'s> {
    Text(&'s str),
    Number(&'s str),
}

/// Iterator over the alternating text and number tokens of a string.
struct TokenIter<'a> {
    s: &'a str,
    start: usize,
    index: usize,
    is_number: bool,
}

impl<'a> TokenIter<'a> {
    fn new(s: &'a str) -> Self {
        let is_number = s.as_bytes().first().is_some_and(u8::is_ascii_digit);
        Self {
            s,
            start: 0,
            index: usize::from(!s.is_empty()),
            is_number,
        }
    }
}

impl<'a> Iterator for TokenIter<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.start >= self.s.len() {
            return None;
        }

        let bytes = self.s.as_bytes();
        while self.index < bytes.len() && bytes[self.index].is_ascii_digit() == self.is_number {
            self.index += 1;
        }

        let token = if self.is_number {
            Token::Number(&self.s[self.start..self.index])
        } else {
            Token::Text(&self.s[self.start..self.index])
        };

        self.start = self.index;
        if self.index < bytes.len() {
            self.is_number = bytes[self.index].is_ascii_digit();
        }

        Some(token)
    }
}

/// Compares two strings using natural ordering. Note:
///
/// - Numeric substrings are compared by numeric value.
/// - Non-numeric substrings are compared lexicographically.
/// - Shorter strings will come first.
#[inline]
pub fn natural_str_cmp(left: &str, right: &str) -> Ordering {
    // We have a max amount of tokens; 16 was chosen as a reasonable upper limit
    // for typical identifiers. Strings that exceed this fall back to a full
    // tokenization so the comparison is still correct.
    const MAX_TOKENS: usize = 16;

    // Tokenize both strings into fixed-size stack buffers.
    let mut l_tokens: [Token<'_>; MAX_TOKENS] = array::from_fn(|_| Token::Text(""));
    let mut r_tokens: [Token<'_>; MAX_TOKENS] = array::from_fn(|_| Token::Text(""));

    let l_count = tokenize(left, &mut l_tokens);
    let r_count = tokenize(right, &mut r_tokens);

    match (l_count, r_count) {
        (Some(l_count), Some(r_count)) => compare_tokens(
            &l_tokens[..l_count],
            &r_tokens[..r_count],
            natural_cmp_token,
        ),
        _ => {
            let l_tokens: Vec<Token<'_>> = TokenIter::new(left).collect();
            let r_tokens: Vec<Token<'_>> = TokenIter::new(right).collect();
            compare_tokens(&l_tokens, &r_tokens, natural_cmp_token)
        }
    }
}

/// Compares two strings using natural ordering _and_ case-insensitively. Note:
///
/// - **Uses ASCII case-insensitive sorting!**
/// - Numeric substrings are compared by numeric value.
/// - Non-numeric substrings are compared lexicographically.
/// - Shorter strings will come first.
///
/// TODO: Maybe combine the impl with [`natural_str_cmp`].
#[inline]
pub fn natural_str_cmp_insensitive(left: &str, right: &str) -> Ordering {
    // We have a max amount of tokens; 16 was chosen as a reasonable upper limit
    // for typical identifiers. Strings that exceed this fall back to a full
    // tokenization so the comparison is still correct.
    const MAX_TOKENS: usize = 16;

    // Tokenize both strings into fixed-size stack buffers.
    let mut l_tokens: [Token<'_>; MAX_TOKENS] = array::from_fn(|_| Token::Text(""));
    let mut r_tokens: [Token<'_>; MAX_TOKENS] = array::from_fn(|_| Token::Text(""));

    let l_count = tokenize(left, &mut l_tokens);
    let r_count = tokenize(right, &mut r_tokens);

    match (l_count, r_count) {
        (Some(l_count), Some(r_count)) => compare_tokens(
            &l_tokens[..l_count],
            &r_tokens[..r_count],
            natural_cmp_token_insensitive,
        ),
        _ => {
            let l_tokens: Vec<Token<'_>> = TokenIter::new(left).collect();
            let r_tokens: Vec<Token<'_>> = TokenIter::new(right).collect();
            compare_tokens(&l_tokens, &r_tokens, natural_cmp_token_insensitive)
        }
    }
}

/// Tokenize a string into a fixed-size buffer, returning the count written. If
/// the string has more tokens than fit in the buffer, [`None`] is returned.
fn tokenize<'a>(s: &'a str, tokens: &mut [Token<'a>]) -> Option<usize> {
    let mut count: usize = 0;

    for token in TokenIter::new(s) {
        if count == tokens.len() {
            return None;
        }
        tokens[count] = token;
        count += 1;
    }

    Some(count)
}

/// Compare two token lists using the given token comparator.
#[inline]
fn compare_tokens<'a>(
    left: &[Token<'a>], right: &[Token<'a>], cmp: fn(Token<'a>, Token<'a>) -> Ordering,
) -> Ordering {
    for (l, r) in left.iter().zip(right.iter()) {
        match cmp(*l, *r) {
            Ordering::Equal => continue,
            ord => return ord,
        }
    }

    // All compared tokens are equal; shorter token list comes first.
    left.len().cmp(&right.len())
}

/// Compare two tokens at the same position.
#[inline]
fn natural_cmp_token(left: Token<'_>, right: Token<'_>) -> Ordering {
    match (left, right) {
        (Token::Text(l), Token::Text(r)) => l.cmp(r),
        (Token::Number(l), Token::Number(r)) => {
            let l_bytes = l.as_bytes();
            let r_bytes = r.as_bytes();
            match l_bytes.len().cmp(&r_bytes.len()) {
                Ordering::Equal => l_bytes.cmp(r_bytes),
                ord => ord,
            }
        }
        // Text sorts before number if the tokens are not the same type.
        (Token::Text(_), Token::Number(_)) => Ordering::Less,
        (Token::Number(_), Token::Text(_)) => Ordering::Greater,
    }
}

/// Compare two tokens at the same position. Note it is case-insensitive.
#[inline]
fn natural_cmp_token_insensitive(left: Token<'_>, right: Token<'_>) -> Ordering {
    match (left, right) {
        (Token::Text(l), Token::Text(r)) => {
            for (a, b) in l.bytes().zip(r.bytes()) {
                match a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()) {
                    Ordering::Equal => continue,
                    ord => return ord,
                }
            }
            l.len().cmp(&r.len())
        }
        (Token::Number(l), Token::Number(r)) => {
            let l_bytes = l.as_bytes();
            let r_bytes = r.as_bytes();
            match l_bytes.len().cmp(&r_bytes.len()) {
                Ordering::Equal => l_bytes.cmp(r_bytes),
                ord => ord,
            }
        }
        // Text sorts before number if the tokens are not the same type.
        (Token::Text(_), Token::Number(_)) => Ordering::Less,
        (Token::Number(_), Token::Text(_)) => Ordering::Greater,
    }
}

#[cfg(test)]
mod tests {
    use std::cmp::Ordering::{Equal, Greater, Less};

    use super::*;

    /// Verify that the given list of strings is in natural order.
    fn check_natural_order(strs: &[&str]) {
        for (i, &a) in strs.iter().enumerate() {
            for (j, &b) in strs.iter().enumerate() {
                let actual = natural_str_cmp(a, b);
                let expected = i.cmp(&j);

                assert_eq!(
                    actual, expected,
                    "`{a}` and `{b}` gives {actual:?}, but expected {expected:?}"
                );
            }
        }
    }

    #[test]
    fn test_basic_numeric() {
        check_natural_order(&["cpu1", "cpu2", "cpu10", "cpu11"]);
    }

    #[test]
    fn test_disk_names() {
        check_natural_order(&["sda", "sda1", "sda2", "sda10", "sda20", "sdb"]);
    }

    #[test]
    fn test_multiple_segments() {
        check_natural_order(&["core-01", "core-02", "core-10", "socket-01", "socket-02"]);
    }

    /// Digit runs are compared by length first, then by value.
    /// "1.01" (2-digit run "01") sorts after "1.1" (1-digit run "1").
    #[test]
    fn test_leading_zeros() {
        check_natural_order(&["1", "1.0", "1.1", "1.01", "2"]);
    }

    /// Test that text comes before numbers at same position.
    #[test]
    fn test_mixed_text_and_number() {
        check_natural_order(&["a", "a1", "a01", "a02", "b"]);
    }

    /// Strings with more tokens than fit in the stack buffer are still
    /// compared correctly, rather than being treated as equal.
    #[test]
    fn test_more_than_max_tokens() {
        let a = "a1b2c3d4e5f6g7h8i9";
        let b = "a1b2c3d4e5f6g7h8i10";

        assert_eq!(natural_str_cmp(a, b), Less);
        assert_eq!(natural_str_cmp(b, a), Greater);
        assert_eq!(natural_str_cmp_insensitive(a, b), Less);
        assert_eq!(natural_str_cmp_insensitive(b, a), Greater);
    }

    #[test]
    fn test_equal() {
        assert_eq!(natural_str_cmp("hello", "hello"), Equal);
    }

    #[test]
    fn test_empty_strings() {
        assert_eq!(natural_str_cmp("", ""), Equal);
        assert_eq!(natural_str_cmp("", "a"), Less);
        assert_eq!(natural_str_cmp("a", ""), Greater);
        assert_eq!(natural_str_cmp("1", ""), Greater);
        assert_eq!(natural_str_cmp("", "1"), Less);
    }

    #[test]
    fn test_only_numbers() {
        check_natural_order(&["1", "2", "10", "100", "1000"]);
    }

    #[test]
    fn test_only_text() {
        check_natural_order(&["abc", "abca", "abd", "ac"]);
    }

    #[test]
    fn test_case_sensitive() {
        assert_eq!(natural_str_cmp("CPU", "cpu"), Less);
        assert_eq!(natural_str_cmp("bash", "BASH"), Greater);
        assert_eq!(natural_str_cmp("cpu0", "CPU0"), Greater);
        assert_eq!(natural_str_cmp("cpu", "cpu0"), Less);
        assert_eq!(natural_str_cmp("CPU0", "cpu1"), Less);
        assert_eq!(natural_str_cmp("Zsh", "bash"), Less);
    }

    #[test]
    fn test_case_insensitive() {
        assert_eq!(natural_str_cmp_insensitive("CPU", "cpu"), Equal);
        assert_eq!(natural_str_cmp_insensitive("bash", "BASH"), Equal);
        assert_eq!(natural_str_cmp_insensitive("cpu0", "CPU0"), Equal);
        assert_eq!(natural_str_cmp_insensitive("cpu", "cpu0"), Less);
        assert_eq!(natural_str_cmp_insensitive("CPU0", "cpu1"), Less);
        assert_eq!(natural_str_cmp_insensitive("Zsh", "bash"), Greater);
    }
}
