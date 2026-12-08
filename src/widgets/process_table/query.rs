//! How we query processes.
//!
//! Yes, this is a hand-rolled parser. I originally wrote this back in uni where
//! writing a parser was basically a thing I did every year, and parsing crate
//! options were not as good as they are now. This will be rewritten as time
//! goes on, though.

mod and;
mod attribute;
mod error;
mod or;
mod prefix;

use std::{collections::VecDeque, time::Duration};

use and::And;
use attribute::ProcessAttribute;
use error::{QueryError, QueryResult};
use or::Or;
use prefix::Prefix;
use regex::Regex;

use crate::{collection::processes::ProcessHarvest, multi_eq_ignore_ascii_case};

const DELIMITER_LIST: [char; 7] = ['=', '>', '<', '!', '(', ')', '\"'];
const COMPARISON_LIST: [&str; 4] = [">", "=", "<", "!="];

/// A node type that can take a query and read it, advancing the current read
/// state and returning an instance of the node.
trait QueryProcessor {
    fn process(query: &mut VecDeque<String>, regex_options: &QueryOptions) -> QueryResult<Self>
    where
        Self: Sized;
}

/// Process a new regex given a `base` string and some settings.
///
/// TODO: Push this into a struct so I don't have to throw the options around so
/// much.
fn new_regex(base: &str, regex_options: &QueryOptions) -> QueryResult<Regex> {
    let QueryOptions {
        whole_word: is_searching_whole_word,
        ignore_case: is_ignoring_case,
        use_regex: is_searching_with_regex,
    } = regex_options;
    let escaped_regex: String; // Needed for ownership reasons.

    let final_regex_string = &format!(
        "{}{}{}{}",
        if *is_searching_whole_word { "^" } else { "" },
        if *is_ignoring_case { "(?i)" } else { "" },
        if !(*is_searching_with_regex) {
            escaped_regex = regex::escape(base);
            &escaped_regex
        } else {
            base
        },
        if *is_searching_whole_word { "$" } else { "" },
    );

    Ok(Regex::new(final_regex_string)?)
}

/// Options when creating a new query.
#[derive(PartialEq, Eq)]
pub struct QueryOptions {
    /// Whether we only allow matches on the entire word.
    pub whole_word: bool,

    /// Whether to ignore case-sensitivity when searching. On by default.
    pub ignore_case: bool,

    /// Whether we should use regex syntax when searching. If not set, then it
    /// should treat everything as a literal string.
    pub use_regex: bool,
}

impl Default for QueryOptions {
    fn default() -> Self {
        Self {
            ignore_case: true,
            whole_word: false,
            use_regex: false,
        }
    }
}

/// In charge of parsing the given query, case-insensitive, possibly marked
/// by a prefix. For example:
///
/// - Process names: No prefix required, can use regex, match word, or case.
///   Enclosing anything, including prefixes, in quotes, means we treat it as an
///   entire process rather than a prefix.
/// - PIDs: Use prefix `pid`, can use regex or match word.
/// - CPU: Use prefix `cpu`.
/// - MEM: Use prefix `mem`.
/// - STATE: Use prefix `state`.
/// - USER: Use prefix `user`.
/// - GROUP: Use prefix `group`.
/// - Read/s: Use prefix `r`.
/// - Write/s: Use prefix `w`.
/// - Total read: Use prefix `read`.
/// - Total write: Use prefix `write`.
///
/// For queries, whitespaces are our delimiters.  We will merge together any
/// adjacent non-prefixed or quoted elements after splitting to treat as process
/// names. Furthermore, we want to support boolean joiners like AND and OR, and
/// brackets.
pub(crate) fn parse_query(search_query: &str, options: &QueryOptions) -> QueryResult<ProcessQuery> {
    fn process_string_to_filter(
        query: &mut VecDeque<String>, options: &QueryOptions,
    ) -> QueryResult<ProcessQuery> {
        let lhs = Or::process(query, options)?;
        let mut list_of_ors = vec![lhs];

        while query.front().is_some() {
            list_of_ors.push(Or::process(query, options)?);
        }

        Ok(ProcessQuery { query: list_of_ors })
    }

    let mut split_query = VecDeque::new();
    let mut in_quotes = false;

    search_query.split_whitespace().for_each(|s| {
        // From https://stackoverflow.com/a/56923739 get a split but include the parentheses
        let mut last = 0;
        for (index, matched) in s.match_indices(|x| DELIMITER_LIST.contains(&x)) {
            if matched == "\"" {
                // Always split on quote delimiters to open/close quoted
                // sections.
                if last != index {
                    split_query.push_back(s[last..index].to_owned());
                }
                split_query.push_back(matched.to_owned());
                last = index + matched.len();
                in_quotes = !in_quotes;
            } else if !in_quotes {
                // Only split on other delimiters when outside a quoted section,
                // so that special chars like `<` and `>` in `"Thread<15>"` are
                // preserved as literals.
                if last != index {
                    split_query.push_back(s[last..index].to_owned());
                }
                split_query.push_back(matched.to_owned());
                last = index + matched.len();
            }
        }
        if last < s.len() {
            split_query.push_back(s[last..].to_owned());
        }
    });

    // Merge adjacent "!" and "=" tokens into a single "!=" token.
    let mut i = 0;
    while i + 1 < split_query.len() {
        if split_query[i] == "!" && split_query[i + 1] == "=" {
            split_query[i] = "!=".to_owned();
            split_query.remove(i + 1);
        }
        i += 1;
    }

    process_string_to_filter(&mut split_query, options)
}

#[derive(Debug)]
pub struct ProcessQuery {
    /// Remember, AND > OR, but AND must come after OR when we parse.
    query: Vec<Or>,
}

impl ProcessQuery {
    pub(crate) fn check(&self, process: &ProcessHarvest, is_using_command: bool) -> bool {
        self.query
            .iter()
            .all(|ok| ok.check(process, is_using_command))
    }
}

#[derive(Debug)]
enum PrefixType {
    Pid,
    CpuPercentage,
    MemBytes,
    MemPercentage,
    ReadPerSecond,
    WritePerSecond,
    TotalRead,
    TotalWrite,
    Name,
    State,
    User,
    Uid,
    #[cfg(unix)]
    Gid,
    #[cfg(unix)]
    Group,
    Time,
    #[cfg(unix)]
    Nice,
    Priority,
    #[cfg(feature = "gpu")]
    GpuPercentage,
    #[cfg(feature = "gpu")]
    GpuMemoryBytes,
    #[cfg(feature = "gpu")]
    GpuMemoryPercentage,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    Threads,
}

impl PrefixType {
    /// Whether this prefix type is queried as a string.
    pub(super) fn is_string_attribute(&self) -> bool {
        match self {
            PrefixType::Pid
            | PrefixType::Name
            | PrefixType::State
            | PrefixType::User
            | PrefixType::Uid => true,
            #[cfg(unix)]
            PrefixType::Gid | PrefixType::Group => true,
            _ => false,
        }
    }
}

impl std::str::FromStr for PrefixType {
    type Err = QueryError;

    fn from_str(s: &str) -> QueryResult<Self> {
        use PrefixType::*;

        // TODO: Didn't add mem_bytes, total_read, and total_write
        // for now as it causes help to be clogged.

        // TODO: Add a `name` keyword alias so something like `name = blah` is
        // valid.

        let mut result = Name;
        if multi_eq_ignore_ascii_case!(s, "cpu" | "cpu%") {
            result = CpuPercentage;
        } else if multi_eq_ignore_ascii_case!(s, "mem" | "mem%") {
            result = MemPercentage;
        } else if multi_eq_ignore_ascii_case!(s, "memb") {
            result = MemBytes;
        } else if multi_eq_ignore_ascii_case!(s, "read" | "r/s" | "rps") {
            result = ReadPerSecond;
        } else if multi_eq_ignore_ascii_case!(s, "write" | "w/s" | "wps") {
            result = WritePerSecond;
        } else if multi_eq_ignore_ascii_case!(s, "tread" | "t.read") {
            result = TotalRead;
        } else if multi_eq_ignore_ascii_case!(s, "twrite" | "t.write") {
            result = TotalWrite;
        } else if multi_eq_ignore_ascii_case!(s, "pid") {
            result = Pid;
        } else if multi_eq_ignore_ascii_case!(s, "state") {
            result = State;
        } else if multi_eq_ignore_ascii_case!(s, "user") {
            result = User;
        } else if multi_eq_ignore_ascii_case!(s, "uid") {
            result = Uid;
        } else if cfg!(unix) && multi_eq_ignore_ascii_case!(s, "gid") {
            #[cfg(unix)]
            {
                result = Gid;
            }
            #[cfg(not(unix))]
            {
                return Err(QueryError::new("'gid' only works on Unix platforms"));
            }
        } else if cfg!(unix) && multi_eq_ignore_ascii_case!(s, "group") {
            #[cfg(unix)]
            {
                result = Group;
            }
            #[cfg(not(unix))]
            {
                return Err(QueryError::new("'group' only works on Unix platforms"));
            }
        } else if multi_eq_ignore_ascii_case!(s, "time") {
            result = Time;
        } else if cfg!(unix) && multi_eq_ignore_ascii_case!(s, "nice") {
            #[cfg(unix)]
            {
                result = Nice;
            }
            #[cfg(not(unix))]
            {
                return Err(QueryError::new("'nice' only works on Unix platforms"));
            }
        } else if multi_eq_ignore_ascii_case!(s, "priority") {
            result = Priority;
        } else if cfg!(any(target_os = "linux", target_os = "macos"))
            && multi_eq_ignore_ascii_case!(s, "threads")
        {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            {
                result = Threads;
            }
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            {
                return Err(QueryError::new("'threads' only works on Linux/macOS"));
            }
        }
        #[cfg(feature = "gpu")]
        {
            if multi_eq_ignore_ascii_case!(s, "gmem") {
                result = GpuMemoryBytes;
            } else if multi_eq_ignore_ascii_case!(s, "gmem%") {
                result = GpuMemoryPercentage;
            } else if multi_eq_ignore_ascii_case!(s, "gpu%") {
                result = GpuPercentage;
            }
        }
        Ok(result)
    }
}

#[derive(Debug)]
enum QueryComparison {
    Equal,
    NotEqual,
    Less,
    Greater,
    LessOrEqual,
    GreaterOrEqual,
}

#[derive(Debug)]
struct NumericalQuery {
    condition: QueryComparison,
    value: f64,
}

impl NumericalQuery {
    /// Compare `lhs` to the value in the query as `rhs`.
    fn check<I: Into<f64>>(&self, lhs: I) -> bool {
        let lhs: f64 = lhs.into();
        let rhs: f64 = self.value;

        match self.condition {
            QueryComparison::Equal => (lhs - rhs).abs() < f64::EPSILON,
            QueryComparison::NotEqual => (lhs - rhs).abs() >= f64::EPSILON,
            QueryComparison::Less => lhs < rhs,
            QueryComparison::Greater => lhs > rhs,
            QueryComparison::LessOrEqual => lhs <= rhs,
            QueryComparison::GreaterOrEqual => lhs >= rhs,
        }
    }
}

#[derive(Debug)]
struct TimeQuery {
    condition: QueryComparison,
    duration: Duration,
}

impl TimeQuery {
    /// Compare `lhs` to the value in the query as `rhs`.
    fn check(&self, lhs: Duration) -> bool {
        let rhs = self.duration;

        match self.condition {
            QueryComparison::Equal => lhs == rhs,
            QueryComparison::NotEqual => lhs != rhs,
            QueryComparison::Less => lhs < rhs,
            QueryComparison::Greater => lhs > rhs,
            QueryComparison::LessOrEqual => lhs <= rhs,
            QueryComparison::GreaterOrEqual => lhs >= rhs,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn simple_process(name: &str) -> ProcessHarvest {
        ProcessHarvest {
            name: name.into(),
            ..Default::default()
        }
    }

    fn parse_query_no_options(query: &str) -> QueryResult<ProcessQuery> {
        parse_query(
            query,
            &QueryOptions {
                whole_word: false,
                ignore_case: false,
                use_regex: false,
            },
        )
    }

    #[test]
    fn basic_query() {
        let query = parse_query_no_options("test").unwrap();

        let exact_match = simple_process("test");
        let contains = simple_process("test string");
        let invalid = simple_process("no");

        assert!(query.check(&exact_match, false));
        assert!(query.check(&contains, false));
        assert!(!query.check(&invalid, false));
    }

    #[test]
    fn basic_or_query() {
        let query = parse_query_no_options("a or b").unwrap();

        let a = simple_process("a");
        let b = simple_process("b");
        let invalid = simple_process("c");

        assert!(query.check(&a, false));
        assert!(query.check(&b, false));
        assert!(!query.check(&invalid, false));
    }

    #[test]
    fn basic_and_query() {
        let query = parse_query_no_options("a and b").unwrap();

        let a = simple_process("a");
        let b = simple_process("b");
        let c = simple_process("c");
        let a_and_b = simple_process("a and b");

        assert!(!query.check(&a, false));
        assert!(!query.check(&b, false));
        assert!(!query.check(&c, false));
        assert!(query.check(&a_and_b, false));
    }

    #[test]
    fn implied_and_query() {
        let query = parse_query_no_options("a b c").unwrap();

        let a = simple_process("a");
        let b = simple_process("b");
        let c = simple_process("c");
        let all = simple_process("a b c");

        assert!(!query.check(&a, false));
        assert!(!query.check(&b, false));
        assert!(!query.check(&c, false));
        assert!(query.check(&all, false));
    }

    /// Ensure that quoted keywords are treated as strings. In this case, rather
    /// than `"a" OR "b"`, it should be treated as the string `"a or b"`.
    #[test]
    fn quoted_query() {
        let query = parse_query_no_options("a \"or\" b").unwrap();

        let a = simple_process("a");
        let b = simple_process("b");
        let or = simple_process("or");
        let valid = simple_process("a \"or\" b"); // This is valid as the query is "match a word with a, or, and b".
        let valid_2 = simple_process("a or b");
        let valid_3 = simple_process("a \"or\" b \"or\" c");

        assert!(!query.check(&a, false));
        assert!(!query.check(&b, false));
        assert!(!query.check(&or, false));
        assert!(query.check(&valid, false));
        assert!(query.check(&valid_2, false));
        assert!(query.check(&valid_3, false));
    }

    /// Ensure that multi-word quoted keywords are treated as strings. In this
    /// case, rather than `"a" OR "b"`, it should be treated as the string
    /// `"a or b"`.
    #[test]
    fn quoted_multi_word_query() {
        let query = parse_query_no_options("\"a or b\"").unwrap();

        let a = simple_process("a");
        let b = simple_process("b");
        let or = simple_process("or");
        let valid = simple_process("a or b");
        let valid_2 = simple_process("a or b \"or\" c");
        let invalid_no_regex = simple_process("a \"or\" b"); // Invalid now as the query is one big string!

        assert!(!query.check(&a, false));
        assert!(!query.check(&b, false));
        assert!(!query.check(&or, false));
        assert!(query.check(&valid, false));
        assert!(query.check(&valid_2, false));
        assert!(!query.check(&invalid_no_regex, false));
    }

    #[test]
    fn basic_cpu_query() {
        let query = parse_query_no_options("cpu > 50").unwrap();

        let mut over = simple_process("a");
        over.cpu_usage_percent = 60.0;

        let mut under = simple_process("a");
        under.cpu_usage_percent = 40.0;

        let mut exact = simple_process("a");
        exact.cpu_usage_percent = 50.0;

        assert!(query.check(&over, false));
        assert!(!query.check(&under, false));
        assert!(!query.check(&exact, false));
    }

    #[test]
    fn basic_mem_query() {
        let query = parse_query_no_options("memb > 1 GiB").unwrap();

        let mut over = simple_process("a");
        over.mem_usage = 2 * 1024 * 1024 * 1024;

        let mut under = simple_process("a");
        under.mem_usage = 0;

        let mut exact = simple_process("a");
        exact.mem_usage = 1024 * 1024 * 1024;

        assert!(query.check(&over, false));
        assert!(!query.check(&under, false));
        assert!(!query.check(&exact, false));
    }

    /// This test sees if parentheses work.
    #[test]
    fn nested_query_1() {
        let query = parse_query_no_options("(a or b) and (c or a)").unwrap();

        let a = simple_process("a");
        let b = simple_process("b");
        let c = simple_process("c");
        let d = simple_process("d");

        assert!(query.check(&a, false));
        assert!(!query.check(&b, false));
        assert!(!query.check(&c, false));
        assert!(!query.check(&d, false));
    }

    /// This test sees if parentheses and mixed query types work.
    #[test]
    fn nested_query_2() {
        let query = parse_query_no_options("(cpu > 10 or cpu < 5) and (c or a)").unwrap();

        let mut a_valid_1 = simple_process("a");
        a_valid_1.cpu_usage_percent = 100.0;

        let mut a_valid_2 = simple_process("a");
        a_valid_2.cpu_usage_percent = 1.0;

        let mut a_invalid = simple_process("a");
        a_invalid.cpu_usage_percent = 6.0;

        let mut c = simple_process("c");
        c.cpu_usage_percent = 50.0;

        let mut b = simple_process("b");
        b.cpu_usage_percent = 50.0;

        let mut d = simple_process("d");
        d.cpu_usage_percent = 6.0;

        assert!(query.check(&a_valid_1, false));
        assert!(query.check(&a_valid_2, false));
        assert!(query.check(&c, false));

        assert!(!query.check(&a_invalid, false));
        assert!(!query.check(&b, false));
        assert!(!query.check(&d, false));
    }

    /// This test adds a further layer of nesting to consider.
    #[test]
    fn nested_query_3() {
        let query =
            parse_query_no_options("((cpu > 10 or cpu < 5) or d) and ((c or a) or d)").unwrap();

        let mut a_valid_1 = simple_process("a");
        a_valid_1.cpu_usage_percent = 100.0;

        let mut a_valid_2 = simple_process("a");
        a_valid_2.cpu_usage_percent = 1.0;

        let mut a_invalid = simple_process("a");
        a_invalid.cpu_usage_percent = 6.0;

        let mut c = simple_process("c");
        c.cpu_usage_percent = 50.0;

        let mut b = simple_process("b");
        b.cpu_usage_percent = 50.0;

        let mut d = simple_process("d");
        d.cpu_usage_percent = 6.0;

        assert!(query.check(&a_valid_1, false));
        assert!(query.check(&a_valid_2, false));
        assert!(query.check(&c, false));
        assert!(query.check(&d, false));

        assert!(!query.check(&a_invalid, false));
        assert!(!query.check(&b, false));
    }

    #[test]
    fn ambiguous_precedence_1() {
        let query = parse_query_no_options("a and b or c").unwrap();

        let a = simple_process("a");
        let b = simple_process("b");
        let c = simple_process("c");

        assert!(!query.check(&a, false));
        assert!(!query.check(&b, false));
        assert!(query.check(&c, false));
    }

    #[test]
    fn ambiguous_precedence_2() {
        let query = parse_query_no_options("a or b and c").unwrap();

        let a = simple_process("a");
        let b = simple_process("b");
        let c = simple_process("c");

        assert!(query.check(&a, false));
        assert!(!query.check(&b, false));
        assert!(!query.check(&c, false));
    }

    /// Test if a complicated query even parses.
    #[test]
    fn parse_complicated_query() {
        parse_query_no_options(
            "cpu > 10.5 AND (memb = 1 MiB || state = sleeping) and (a or b) and (read >= 0 or write >= 0)",

        )
        .unwrap();
    }

    /// Test empty quotes works.
    #[test]
    fn parse_empty_quotes() {
        parse_query_no_options("\"\"").unwrap();
        parse_query_no_options("\"\"\"\"").unwrap();
        parse_query_no_options("\"\" OR \"\"").unwrap();
    }

    #[test]
    fn search_empty_quotes() {
        let a = parse_query_no_options("\"\"").unwrap();
        let b = parse_query_no_options("\"\" OR test").unwrap();

        let process = simple_process("test");

        assert!(a.check(&process, false));
        assert!(b.check(&process, false));
    }

    /// Test unfinished quotes error.
    #[test]
    fn parse_unfinished_quotes() {
        parse_query_no_options("\"").unwrap_err();
        parse_query_no_options("\"asdf").unwrap_err();
        parse_query_no_options("asdf\"").unwrap_err();
    }

    /// Test a fix for a bug with closing quotations. The problem seems to arise
    /// from quotes being used as an argument to a prefix... but this should
    /// probably be valid.
    #[test]
    fn parse_nested_closing_quotes() {
        parse_query_no_options("state = \"test\"").unwrap();
        parse_query_no_options("state = \"2 words\"").unwrap();
        parse_query_no_options("(memb = 1 MiB || state = \"test\")").unwrap();
        parse_query_no_options("(memb = 1 MiB || state = \"2 words\")").unwrap();
    }

    // TODO: Add this after fixed.
    // /// Test if units can ignore spaces from their preceding value.
    // #[test]
    // fn units_with_and_without_spaces() {}

    #[test]
    fn invalid_uncompleted_queries_1() {
        parse_query_no_options("state =").unwrap_err();
        parse_query_no_options("a or").unwrap_err();
        parse_query_no_options("a >").unwrap_err();
    }

    #[track_caller]
    fn invalid_lhs_rhs(op: &str) {
        parse_query_no_options(&format!("a {op} asdf = 100")).unwrap_err();
        parse_query_no_options(&format!("asdf = 100 {op} b")).unwrap_err();
        parse_query_no_options(&format!("a {op} asdf = 100 {op} b")).unwrap_err();

        parse_query_no_options(&format!("asdf = 100 {op} bsdf = \"")).unwrap_err();
        parse_query_no_options(&format!("a {op} bsdf = \"")).unwrap_err();
    }

    #[test]
    fn invalid_or() {
        invalid_lhs_rhs("OR");
        invalid_lhs_rhs("||");
    }

    #[test]
    fn invalid_and() {
        invalid_lhs_rhs("AND");
        invalid_lhs_rhs("&&");
        invalid_lhs_rhs("");
    }

    // /// Test keywords.
    // ///
    // /// TODO: Should these be invalid...?
    // #[test]
    // fn invalid_query_x() {
    //     parse_query_no_options("or").unwrap_err();
    //     parse_query_no_options("and").unwrap_err();
    //     parse_query_no_options("a or >").unwrap_err();
    //     parse_query_no_options("a and >").unwrap_err();
    // }

    #[test]
    fn test_command_check() {
        let query = parse_query_no_options("command").unwrap();

        let mut process_a = simple_process("test");
        process_a.command = "command".into();

        let mut process_b = simple_process("test");
        process_b.command = "no".into();

        assert!(query.check(&process_a, true));
        assert!(!query.check(&process_b, true));
    }

    #[test]
    fn test_non_ascii_only_1() {
        let query = parse_query_no_options("食").unwrap();

        let process_a = simple_process("施氏食獅史");
        let process_b = simple_process("沒有");

        assert!(query.check(&process_a, false));
        assert!(!query.check(&process_b, false));
    }

    #[test]
    fn test_non_ascii_only_2() {
        let query = parse_query_no_options("परीक्षा").unwrap();

        let process_a = simple_process("परीक्षा");
        let process_b = simple_process("उपलब्ध नहीं है");

        assert!(query.check(&process_a, false));
        assert!(!query.check(&process_b, false));
    }

    #[test]
    fn test_non_ascii_only_3() {
        let query = parse_query_no_options("🇨🇦").unwrap();

        let process_a = simple_process("🇨🇦");
        let process_b = simple_process("❤️🇨🇦❤️");
        let process_c = simple_process("❤️");

        assert!(query.check(&process_a, false));
        assert!(query.check(&process_b, false));
        assert!(!query.check(&process_c, false));
    }

    #[test]
    fn test_non_ascii_only_4() {
        let query = parse_query_no_options("獅 or 狮").unwrap();

        let process_a = simple_process("施氏食獅史");
        let process_b = simple_process("施氏食狮史");
        let process_c = simple_process("沒有");

        assert!(query.check(&process_a, false));
        assert!(query.check(&process_b, false));
        assert!(!query.check(&process_c, false));
    }

    #[test]
    fn test_invalid_non_ascii() {
        parse_query_no_options("cpu = 食").unwrap_err();
    }

    #[test]
    fn test_mixed_unicode() {
        let query = parse_query_no_options("食 or test").unwrap();

        let process_a = simple_process("施氏食獅史");
        let process_b = simple_process("test");
        let process_c = simple_process("施氏食獅史test");
        let process_d = simple_process("沒有");
        let process_e = simple_process("nope");

        assert!(query.check(&process_a, false));
        assert!(query.check(&process_b, false));
        assert!(query.check(&process_c, false));
        assert!(!query.check(&process_d, false));
        assert!(!query.check(&process_e, false));
    }

    #[test]
    fn test_regex_1() {
        let query = parse_query(
            "(a|b)",
            &QueryOptions {
                whole_word: false,
                ignore_case: true,
                use_regex: true,
            },
        )
        .unwrap();

        let process_a = simple_process("abc");
        let process_b = simple_process("test");

        assert!(query.check(&process_a, false));
        assert!(!query.check(&process_b, false));
    }

    #[test]
    fn test_regex_2() {
        let query = parse_query(
            "^a.*z$",
            &QueryOptions {
                whole_word: false,
                ignore_case: true,
                use_regex: true,
            },
        )
        .unwrap();

        let process_a = simple_process("atoz");
        let process_b = simple_process("atob");
        let process_c = simple_process("ytoz");
        let process_d = simple_process("atozoops");

        assert!(query.check(&process_a, false));
        assert!(!query.check(&process_b, false));
        assert!(!query.check(&process_c, false));
        assert!(!query.check(&process_d, false));
    }

    #[test]
    fn test_whole_word_1() {
        let query = parse_query(
            "test",
            &QueryOptions {
                whole_word: true,
                ignore_case: true,
                use_regex: false,
            },
        )
        .unwrap();

        let process_a = simple_process("test");
        let process_b = simple_process("testa");
        let process_c = simple_process("atest");

        assert!(query.check(&process_a, false));
        assert!(!query.check(&process_b, false));
        assert!(!query.check(&process_c, false));
    }

    #[test]
    fn test_case_sensitive_1() {
        let query = parse_query(
            "tEsT",
            &QueryOptions {
                whole_word: false,
                ignore_case: false,
                use_regex: false,
            },
        )
        .unwrap();

        let process_a = simple_process("tEsT");
        let process_b = simple_process("tEsT a");
        let process_c = simple_process("a tEsT");

        assert!(query.check(&process_a, false));
        assert!(query.check(&process_b, false));
        assert!(query.check(&process_c, false));

        let process_d = simple_process("test");
        let process_e = simple_process("test a");
        let process_f = simple_process("a test");

        assert!(!query.check(&process_d, false));
        assert!(!query.check(&process_e, false));
        assert!(!query.check(&process_f, false));
    }

    #[cfg(feature = "gpu")]
    #[test]
    fn test_gpu_queries() {
        let mem = parse_query_no_options("gmem > 50 b").unwrap();
        let mem_percent = parse_query_no_options("gmem% = 50").unwrap();
        let use_percent = parse_query_no_options("gpu% = 50").unwrap();

        let mut process_a = simple_process("test");
        process_a.gpu_mem = 100;
        process_a.gpu_mem_percent = 50.0;
        process_a.gpu_util = 50;

        assert!(mem.check(&process_a, false));
        assert!(mem_percent.check(&process_a, false));
        assert!(use_percent.check(&process_a, false));

        let mut process_b = simple_process("test");
        process_b.gpu_mem = 0;
        process_b.gpu_mem_percent = 10.0;
        process_b.gpu_util = 10;

        assert!(!mem.check(&process_b, false));
        assert!(!mem_percent.check(&process_b, false));
        assert!(!use_percent.check(&process_b, false));
    }

    /// Test GPU queries that involve invalid string comparisons.
    #[cfg(feature = "gpu")]
    #[test]
    fn test_invalid_gpu_queries() {
        parse_query_no_options("gmem = \"what\"").unwrap_err();
        parse_query_no_options("gmem% = \"the\"").unwrap_err();
        parse_query_no_options("gpu% = \"heck\"").unwrap_err();
    }

    // TODO: Test all attribute keywords (e.g. cpu, mem, etc.)
    // #[test]
    // fn test_all_attribute_keywords() {}

    // TODO: Support 'bytes' or similar
    // #[test]
    // fn test_bytes_keyword() {
    //     let mem = parse_query_no_options("mem > 50 bytes").unwrap();
    //     let mut process_a = simple_process("test");
    //     process_a.mem_usage = 100;

    //     assert!(mem.check(&process_a, false));
    // }

    /// Basic numerical non-equality operator test.
    #[test]
    fn numerical_not_equal_query() {
        let query = parse_query_no_options("cpu != 50").unwrap();

        let mut equal = simple_process("a");
        equal.cpu_usage_percent = 50.0;

        let mut other = simple_process("a");
        other.cpu_usage_percent = 40.0;

        assert!(!query.check(&equal, false));
        assert!(query.check(&other, false));
    }

    /// `!=` should tokenize the same whether written as `foo!=bar` or
    /// `foo != bar`.
    #[test]
    fn not_equal_tokenizes_without_spaces() {
        let spaced = parse_query_no_options("cpu != 50").unwrap();
        let joined = parse_query_no_options("cpu!=50").unwrap();

        let mut proc = simple_process("a");
        proc.cpu_usage_percent = 40.0;

        assert!(spaced.check(&proc, false));
        assert!(joined.check(&proc, false));
    }

    /// Test the non-equality operator with time.
    #[test]
    fn time_not_equal_query() {
        let query = parse_query_no_options("time != 1h").unwrap();

        let mut equal = simple_process("a");
        equal.time = Duration::from_secs(3600);

        let mut other = simple_process("a");
        other.time = Duration::from_secs(60);

        assert!(!query.check(&equal, false));
        assert!(query.check(&other, false));
    }

    /// Test state queries with the non-equality operator. This also tests that
    /// string comparisons.
    #[test]
    fn state_not_equal_query() {
        let query = parse_query_no_options("state != sleeping").unwrap();

        let mut sleeping = simple_process("a");
        sleeping.process_state.0 = "sleeping";

        let mut running = simple_process("a");
        running.process_state.0 = "running";

        assert!(!query.check(&sleeping, false));
        assert!(query.check(&running, false));
    }

    /// Test byte unit searches work with the non-equality operator.
    #[test]
    fn mem_bytes_not_equal_with_unit() {
        let query = parse_query_no_options("memb != 1 GiB").unwrap();

        let mut equal = simple_process("a");
        equal.mem_usage = 1024 * 1024 * 1024;

        let mut other = simple_process("a");
        other.mem_usage = 0;

        assert!(!query.check(&equal, false));
        assert!(query.check(&other, false));
    }

    /// `!(...)` negates a whole group.
    #[test]
    fn negate_group_query() {
        let query = parse_query_no_options("!(cpu > 5 or a)").unwrap();

        let mut high_cpu = simple_process("b");
        high_cpu.cpu_usage_percent = 10.0;

        let name_match = simple_process("a");

        let mut low_cpu_no_match = simple_process("b");
        low_cpu_no_match.cpu_usage_percent = 1.0;

        assert!(!query.check(&high_cpu, false));
        assert!(!query.check(&name_match, false));
        assert!(query.check(&low_cpu_no_match, false));
    }

    /// `!name` negates a bare-name match.
    #[test]
    fn negate_bare_name_query() {
        let query = parse_query_no_options("!firefox").unwrap();

        let firefox = simple_process("firefox");
        let other = simple_process("btm");

        assert!(!query.check(&firefox, false));
        assert!(query.check(&other, false));
    }

    /// `!"..."` negates a quoted-name match.
    #[test]
    fn negate_quoted_name_query() {
        let query = parse_query_no_options("!\"a or b\"").unwrap();

        let exact = simple_process("a or b");
        let other = simple_process("c");

        assert!(!query.check(&exact, false));
        assert!(query.check(&other, false));
    }

    /// `!!x` is double negation, which should behave like `x`.
    #[test]
    fn double_negate_query_a() {
        let query = parse_query_no_options("!!firefox").unwrap();

        let firefox = simple_process("firefox");
        let other = simple_process("btm");

        assert!(query.check(&firefox, false));
        assert!(!query.check(&other, false));
    }

    /// `!!(cpu > 5)` is double negation, which should behave like `cpu > 5`.
    #[test]
    fn double_negate_query_b() {
        let query = parse_query_no_options("!!(cpu > 5) ").unwrap();

        let mut big = simple_process("big");
        big.cpu_usage_percent = 10.0;
        let mut small = simple_process("small");
        small.cpu_usage_percent = 1.0;

        assert!(query.check(&big, false));
        assert!(!query.check(&small, false));
    }

    /// `!` composes with `and`/`or`.
    #[test]
    fn negate_with_boolean_operators() {
        let query = parse_query_no_options("!firefox and cpu > 5").unwrap();

        let mut firefox = simple_process("firefox");
        firefox.cpu_usage_percent = 10.0;

        let mut other_high = simple_process("btm");
        other_high.cpu_usage_percent = 10.0;

        let mut other_low = simple_process("btm");
        other_low.cpu_usage_percent = 1.0;

        assert!(!query.check(&firefox, false));
        assert!(query.check(&other_high, false));
        assert!(!query.check(&other_low, false));
    }

    /// A bare `!` with nothing parseable after it must be rejected so that it
    /// doesn't silently become `name = "!"`. The literal form `"!"` still
    /// works.
    #[test]
    fn lone_bang_is_rejected() {
        parse_query_no_options("!").unwrap_err();
        parse_query_no_options("! ").unwrap_err();
        parse_query_no_options("!)").unwrap_err();
        parse_query_no_options("(!)").unwrap_err();
    }

    /// A quoted `"!"` as the RHS of a prefixed string query should match the
    /// literal `!`, not be treated as an operator.
    #[test]
    fn user_equals_quoted_bang() {
        let query = parse_query_no_options("user = \"!\"").unwrap();

        let mut with_bang = simple_process("a");
        with_bang.user = Some("!".into());

        let mut other = simple_process("a");
        other.user = Some("root".into());

        assert!(query.check(&with_bang, false));
        assert!(!query.check(&other, false));
    }

    /// A quoted `"!"` as the RHS of a prefixed string query with "!=" should
    /// not match the literal `!`, nor should it be treated as an operator.
    #[test]
    fn user_negated_equals_quoted_bang() {
        let query = parse_query_no_options("user != \"!\"").unwrap();

        let mut with_bang = simple_process("a");
        with_bang.user = Some("!".into());

        let mut other = simple_process("a");
        other.user = Some("root".into());

        assert!(!query.check(&with_bang, false));
        assert!(query.check(&other, false));
    }

    /// A quoted `"!"` should remain a valid literal-name match.
    #[test]
    fn quoted_bang_matches_literal() {
        let query = parse_query_no_options("\"!\"").unwrap();

        let with_bang = simple_process("foo!");
        let without = simple_process("foo");

        assert!(query.check(&with_bang, false));
        assert!(!query.check(&without, false));
    }

    /// Quoted angle brackets should be treated as literal characters in name
    /// matches.
    #[test]
    fn quoted_angle_brackets_match_literal() {
        let query = parse_query_no_options("\"Thread<15>\"").unwrap();

        let matching = simple_process("Thread<15>");
        let non_matching = simple_process("Thread");

        assert!(query.check(&matching, false));
        assert!(!query.check(&non_matching, false));
    }

    /// A quoted `=` should be treated as a literal character in name matches.
    #[test]
    fn quoted_equals_matches_literal() {
        let query = parse_query_no_options("\"a=b\"").unwrap();

        let matching = simple_process("a=b");
        let non_matching = simple_process("ab");

        assert!(query.check(&matching, false));
        assert!(!query.check(&non_matching, false));
    }

    /// A quoted `!=` should be treated as a literal character sequence in name
    /// matches.
    #[test]
    fn quoted_not_equals_matches_literal() {
        let query = parse_query_no_options("\"a!=b\"").unwrap();

        let matching = simple_process("a!=b");
        let non_matching = simple_process("ab");

        assert!(query.check(&matching, false));
        assert!(!query.check(&non_matching, false));
    }

    /// Quoted parentheses should be treated as literal characters in name
    /// matches.
    #[test]
    fn quoted_parens_match_literal() {
        let query = parse_query_no_options("\"a(b)\"").unwrap();

        let matching = simple_process("a(b)");
        let non_matching = simple_process("ab");

        assert!(query.check(&matching, false));
        assert!(!query.check(&non_matching, false));
    }

    /// Trailing operators with no RHS must error.
    #[test]
    fn not_equal_missing_value_is_rejected() {
        parse_query_no_options("user !=").unwrap_err();
        parse_query_no_options("state !=").unwrap_err();
        parse_query_no_options("time !=").unwrap_err();
    }

    /// Some miscellaneous invalid string searches involving negation (`!`)
    /// parsing.
    #[test]
    fn misc_invalid_bang_search() {
        parse_query_no_options("user = !").unwrap_err();
        parse_query_no_options("user != !").unwrap_err();
        parse_query_no_options("pid = !").unwrap_err();
        parse_query_no_options("state !").unwrap_err();
        parse_query_no_options("!cpu > 5").unwrap_err();
        parse_query_no_options("! cpu > 5").unwrap_err();
    }

    /// `=!` is not a valid operator.
    #[test]
    fn reversed_bang_equal_is_rejected() {
        parse_query_no_options("cpu =!").unwrap_err();
        parse_query_no_options("cpu = !").unwrap_err();
        parse_query_no_options("cpu = ! 5").unwrap_err();
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn threads_query() {
        let query = parse_query_no_options("threads > 5").unwrap();

        let many = ProcessHarvest {
            num_threads: Some(10),
            ..Default::default()
        };
        let few = ProcessHarvest {
            num_threads: Some(2),
            ..Default::default()
        };
        let unknown = ProcessHarvest::default();

        assert!(query.check(&many, false));
        assert!(!query.check(&few, false));
        assert!(!query.check(&unknown, false));
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    #[test]
    fn threads_query_skipped() {
        let err = parse_query_no_options("threads > 5")
            .expect_err("this type of query is not supported on this platform, it should fail!");

        parse_query_no_options("threads").expect(
            "this should be fine on non-Linux/macOS, it falls back to treating it as a name",
        );
    }

    /// `!=` with a non-numeric RHS should fail.
    #[test]
    fn not_equal_non_numeric_rhs_is_rejected() {
        parse_query_no_options("cpu != abc").unwrap_err();
    }

    /// Test that uid queries work/fail where expected.
    #[test]
    #[cfg(target_family = "unix")]
    fn test_uid_queries() {
        let thousand_uid = ProcessHarvest {
            uid: Some(1000.into()),
            ..Default::default()
        };

        let zero_uid = ProcessHarvest {
            uid: Some(0.into()),
            ..Default::default()
        };

        let no_uid = ProcessHarvest::default();

        let similar = ProcessHarvest {
            uid: Some(10001.into()),
            ..Default::default()
        };

        // Test match.
        let query = parse_query_no_options("uid = 1000").unwrap();
        assert!(query.check(&thousand_uid, false));
        assert!(!query.check(&zero_uid, false));

        // N/A won't match.
        assert!(!query.check(&no_uid, false));

        // Similar will match unless we set exact.
        assert!(query.check(&similar, false));
        let exact_query = parse_query(
            "uid = 1000",
            &QueryOptions {
                whole_word: true,
                ignore_case: false,
                use_regex: false,
            },
        )
        .unwrap();
        assert!(!exact_query.check(&similar, false));

        // Test NEQ
        let query_ne = parse_query_no_options("uid != 1000").unwrap();
        assert!(query_ne.check(&zero_uid, false));
        assert!(!query_ne.check(&thousand_uid, false));

        // Numeric queries should fail.
        parse_query_no_options("uid >= 1000").unwrap_err();
    }

    /// Test that gid queries work/fail where expected.
    #[cfg(unix)]
    #[test]
    fn test_gid_queries() {
        let thousand_gid = ProcessHarvest {
            gid: Some(1000u32),
            ..Default::default()
        };

        let zero_gid = ProcessHarvest {
            gid: Some(0u32),
            ..Default::default()
        };

        let no_gid = ProcessHarvest::default();

        let similar = ProcessHarvest {
            gid: Some(10001u32),
            ..Default::default()
        };

        // Test match.
        let query = parse_query_no_options("gid = 1000").unwrap();
        assert!(query.check(&thousand_gid, false));
        assert!(!query.check(&zero_gid, false));

        // N/A won't match.
        assert!(!query.check(&no_gid, false));

        // Similar will match unless we set exact.
        assert!(query.check(&similar, false));
        let exact_query = parse_query(
            "gid = 1000",
            &QueryOptions {
                whole_word: true,
                ignore_case: false,
                use_regex: false,
            },
        )
        .unwrap();
        assert!(!exact_query.check(&similar, false));

        // Test NEQ
        let query_ne = parse_query_no_options("gid != 1000").unwrap();
        assert!(query_ne.check(&zero_gid, false));
        assert!(!query_ne.check(&thousand_gid, false));

        // Numeric queries should fail.
        parse_query_no_options("gid >= 1000").unwrap_err();
    }

    /// Test that group queries work/fail where expected.
    #[cfg(unix)]
    #[test]
    fn test_group_queries() {
        let wheel = ProcessHarvest {
            group: Some("wheel".into()),
            ..Default::default()
        };

        let staff = ProcessHarvest {
            group: Some("staff".into()),
            ..Default::default()
        };

        let no_group = ProcessHarvest::default();

        // Test match.
        let query = parse_query_no_options("group = wheel").unwrap();
        assert!(query.check(&wheel, false));
        assert!(!query.check(&staff, false));

        // N/A won't match.
        assert!(!query.check(&no_group, false));

        // Test NEQ
        let query_ne = parse_query_no_options("group != wheel").unwrap();
        assert!(query_ne.check(&staff, false));
        assert!(!query_ne.check(&wheel, false));

        // Numeric queries should fail.
        parse_query_no_options("group >= 1000").unwrap_err();
    }

    /// This was previously a bug! We're testing against it now.
    #[test]
    fn ensure_non_numeric_gt_lt_is_rejected() {
        // PID
        parse_query_no_options("pid > 1000").unwrap_err();
        parse_query_no_options("pid < 1000").unwrap_err();

        // Command
        parse_query_no_options("command > 1000").unwrap_err();
        parse_query_no_options("command < 1000").unwrap_err();

        // UID
        parse_query_no_options("uid > 1000").unwrap_err();
        parse_query_no_options("uid < 1000").unwrap_err();

        // GID
        parse_query_no_options("gid > 1000").unwrap_err();
        parse_query_no_options("gid < 1000").unwrap_err();

        // Group
        parse_query_no_options("group > wheel").unwrap_err();
        parse_query_no_options("group < wheel").unwrap_err();
    }
}
