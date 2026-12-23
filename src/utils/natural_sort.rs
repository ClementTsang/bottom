//! Natural string sorting for bottom. Based on <https://github.com/lifthrasiir/rust-natord>.

use std::cmp::Ordering;

/// A single token.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Token<'s> {
    Text(&'s str),
    Number(&'s str),
}

struct TokenIter<'s> {
    s: &'s str,
    position: usize,
}

impl<'s> TokenIter<'s> {
    fn new(s: &'s str) -> Self {
        Self { s, position: 0 }
    }
}

impl<'s> Iterator for TokenIter<'s> {
    type Item = Token<'s>;

    fn next(&mut self) -> Option<Self::Item> {
        let bytes = self.s.as_bytes();
        let start = self.position;
        if start == bytes.len() {
            return None;
        }

        let is_number = bytes[start].is_ascii_digit();
        self.position += 1;
        while self.position < bytes.len() && bytes[self.position].is_ascii_digit() == is_number {
            self.position += 1;
        }

        let token = &self.s[start..self.position];
        Some(if is_number {
            Token::Number(token)
        } else {
            Token::Text(token)
        })
    }
}

/// Compares two strings using natural ordering. Note:
///
/// - Numeric substrings are compared by numeric value.
/// - Non-numeric substrings are compared lexicographically.
/// - Shorter strings will come first.
#[inline]
pub fn natural_str_cmp(left: &str, right: &str) -> Ordering {
    natural_cmp(left, right, natural_cmp_token)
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
    natural_cmp(left, right, natural_cmp_token_insensitive)
}

#[inline]
fn natural_cmp(
    left: &str, right: &str, compare_tokens: fn(Token<'_>, Token<'_>) -> Ordering,
) -> Ordering {
    let mut left_tokens = TokenIter::new(left);
    let mut right_tokens = TokenIter::new(right);

    loop {
        match (left_tokens.next(), right_tokens.next()) {
            (Some(left), Some(right)) => match compare_tokens(left, right) {
                Ordering::Equal => continue,
                ordering => return ordering,
            },
            (Some(_), None) => return Ordering::Greater,
            (None, Some(_)) => return Ordering::Less,
            (None, None) => return Ordering::Equal,
        }
    }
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

    fn check_natural_order_insensitive(strs: &[&str]) {
        for (i, &a) in strs.iter().enumerate() {
            for (j, &b) in strs.iter().enumerate() {
                let actual = natural_str_cmp_insensitive(a, b);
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
        check_natural_order_insensitive(&["cpu1", "cpu2", "cpu10", "cpu11"]);
    }

    #[test]
    fn test_disk_names() {
        check_natural_order(&["sda", "sda1", "sda2", "sda10", "sda20", "sdb"]);
        check_natural_order_insensitive(&["sda", "sda1", "sda2", "sda10", "sda20", "sdb"]);
    }

    #[test]
    fn test_multiple_segments() {
        check_natural_order(&["core-01", "core-02", "core-10", "socket-01", "socket-02"]);
        check_natural_order_insensitive(&[
            "core-01",
            "core-02",
            "core-10",
            "socket-01",
            "socket-02",
        ]);
    }

    /// Digit runs are compared by length first, then by value.
    /// "1.01" (2-digit run "01") sorts after "1.1" (1-digit run "1").
    #[test]
    fn test_leading_zeros() {
        check_natural_order(&["1", "1.0", "1.1", "1.01", "2"]);
        check_natural_order_insensitive(&["1", "1.0", "1.1", "1.01", "2"]);
    }

    /// Test that text comes before numbers at same position.
    #[test]
    fn test_mixed_text_and_number() {
        check_natural_order(&["a", "a1", "a01", "a02", "b"]);
        check_natural_order_insensitive(&["a", "a1", "a01", "a02", "b"]);
    }

    #[test]
    fn test_equal() {
        assert_eq!(natural_str_cmp("hello", "hello"), Equal);
    }

    #[test]
    fn test_longer() {
        let to_check = [
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa1",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa01",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa02",
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbabbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbabbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb01",
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbabbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb02",
        ];

        check_natural_order(&to_check);
        check_natural_order_insensitive(&to_check);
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
        check_natural_order_insensitive(&["1", "2", "10", "100", "1000"]);
    }

    #[test]
    fn test_only_text() {
        check_natural_order(&["abc", "abca", "abd", "ac"]);
        check_natural_order_insensitive(&["abc", "abca", "abd", "ac"]);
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
