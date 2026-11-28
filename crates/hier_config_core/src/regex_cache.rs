//! Process-wide cache of compiled regular expressions.
//!
//! Rule evaluation, parsing and remediation all match the same handful of patterns
//! against every line and every node of a configuration. Compiling a regex costs
//! orders of magnitude more than running it, so compiling on each use dominates the
//! runtime of every traversal. Patterns are compiled once here and shared thereafter.
//!
//! Each engine retains at most 512 entries, including failed compilations.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

type Cache<T> = RwLock<HashMap<Box<str>, Option<Arc<T>>>>;
const CACHE_CAPACITY: usize = 512;

/// Translates Python-only regex syntax the Rust engines reject.
///
/// Python spells the end-of-string anchor `\Z`; both `regex` and `fancy-regex`
/// spell it `\z`. Without this a pattern such as `^foo \S+\Z` fails to compile and
/// silently matches nothing. Only a genuine escape is rewritten: in `\\Z` the
/// backslash is itself escaped, so the `Z` is a literal and must be left alone.
fn translate_python_syntax(pattern: &str) -> std::borrow::Cow<'_, str> {
    if !pattern.contains(r"\Z") {
        return std::borrow::Cow::Borrowed(pattern);
    }
    let mut out = String::with_capacity(pattern.len());
    let mut pending_backslashes = 0usize;
    for character in pattern.chars() {
        if character == '\\' {
            pending_backslashes += 1;
            out.push('\\');
            continue;
        }
        if character == 'Z' && pending_backslashes % 2 == 1 {
            out.push('z');
        } else {
            out.push(character);
        }
        pending_backslashes = 0;
    }
    std::borrow::Cow::Owned(out)
}

fn lookup<T, F>(cache: &Cache<T>, pattern: &str, compile: F) -> Option<Arc<T>>
where
    F: FnOnce(&str) -> Option<T>,
{
    if let Some(cached) = cache.read().unwrap().get(pattern) {
        return cached.clone();
    }

    let compiled = compile(pattern).map(Arc::new);
    let mut entries = cache.write().unwrap();
    // Another thread may have compiled the same pattern while the lock was released.
    if let Some(cached) = entries.get(pattern) {
        return cached.clone();
    }
    if entries.len() >= CACHE_CAPACITY
        && let Some(key) = entries.keys().next().cloned()
    {
        entries.remove(&key);
    }
    entries.insert(pattern.into(), compiled.clone());
    compiled
}

/// Returns a compiled [`regex::Regex`], or `None` when the pattern is invalid.
pub fn regex(pattern: &str) -> Option<Arc<regex::Regex>> {
    static CACHE: OnceLock<Cache<regex::Regex>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    lookup(cache, pattern, |p| {
        regex::Regex::new(&translate_python_syntax(p)).ok()
    })
}

/// Compiles a rule pattern, rejecting syntax that the linear-time engine cannot
/// implement rather than silently omitting a user-supplied rule.
///
/// # Errors
///
/// Returns a descriptive error for invalid or unsupported syntax.
pub fn rule_regex(pattern: &str) -> Result<Arc<regex::Regex>, String> {
    regex(pattern).ok_or_else(|| {
        format!(
            "invalid or unsupported rule regex {pattern:?}; \
             substitutions, idempotency keys and object names require Rust regex syntax"
        )
    })
}

/// Matching-only patterns can use bounded backtracking for lookaround.
#[derive(Clone, Debug)]
pub enum MatchRegex {
    Linear(Arc<regex::Regex>),
    Backtracking(Arc<Backtracker>),
}

impl MatchRegex {
    /// # Errors
    ///
    /// Rejects patterns unsupported by either engine.
    pub fn cached(pattern: &str) -> Result<Self, String> {
        regex(pattern)
            .map(Self::Linear)
            .or_else(|| fancy(pattern).map(Self::Backtracking))
            .ok_or_else(|| format!("invalid or unsupported regex {pattern:?}"))
    }

    /// Like [`Self::cached`], but resolved through a lock-free per-thread memo.
    ///
    /// Lineage rules evaluate the same rule-owned pattern strings for every node, so
    /// the memo is keyed on the pattern's address and length rather than hashing
    /// its bytes and taking the process-wide lock. A hit is confirmed by comparing
    /// the stored text, so a freed and reused buffer can never yield a stale regex.
    ///
    /// # Errors
    ///
    /// Rejects patterns unsupported by either engine.
    pub fn local(pattern: &str) -> Result<Self, String> {
        type Entry = (Box<str>, Result<MatchRegex, String>);
        thread_local! {
            static MEMO: std::cell::RefCell<foldhash::HashMap<(usize, usize), Entry>> =
                std::cell::RefCell::default();
        }
        let key = (pattern.as_ptr() as usize, pattern.len());
        MEMO.with_borrow_mut(|memo| {
            if let Some((text, resolved)) = memo.get(&key)
                && **text == *pattern
            {
                return resolved.clone();
            }
            let resolved = Self::cached(pattern);
            if memo.len() >= CACHE_CAPACITY {
                memo.clear();
            }
            memo.insert(key, (pattern.into(), resolved.clone()));
            resolved
        })
    }

    /// # Errors
    ///
    /// Reports bounded-backtracking failures instead of treating them as nonmatches.
    pub fn is_match(&self, text: &str) -> Result<bool, String> {
        match self {
            Self::Linear(re) => Ok(re.is_match(text)),
            Self::Backtracking(re) => re.is_match(text),
        }
    }
}

/// Converts a Python `re.sub` replacement to the Rust engine's template syntax.
///
/// # Errors
///
/// Rejects malformed escapes and references to groups absent from `re`.
pub fn python_replacement(re: &regex::Regex, replacement: &str) -> Result<String, String> {
    use std::fmt::Write as _;

    let mut output = String::new();
    let mut chars = replacement.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '$' {
            output.push_str("$$");
            continue;
        }
        if character != '\\' {
            output.push(character);
            continue;
        }
        let escaped = chars.next().ok_or("trailing backslash in replacement")?;
        if let Some(literal) = replacement_literal_escape(escaped) {
            output.push(literal);
            continue;
        }
        let group = match escaped {
            'g' => {
                if chars.next() != Some('<') {
                    return Err("expected < after \\g in replacement".into());
                }
                let mut group = String::new();
                loop {
                    match chars.next() {
                        Some('>') => break,
                        Some(c) => group.push(c),
                        None => return Err("unterminated \\g<...> in replacement".into()),
                    }
                }
                group
            }
            '0'..='9' => {
                let mut digits = String::from(escaped);
                if escaped == '0' {
                    for _ in 0..2 {
                        if let Some(c @ '0'..='7') = chars.peek().copied() {
                            digits.push(c);
                            chars.next();
                        } else {
                            break;
                        }
                    }
                    let value = u8::from_str_radix(&digits, 8).map_err(|e| e.to_string())?;
                    output.push(char::from(value));
                    continue;
                }
                if let Some(c @ '0'..='9') = chars.peek().copied() {
                    digits.push(c);
                    chars.next();
                }
                if digits.len() == 2
                    && digits.chars().all(|c| ('0'..='7').contains(&c))
                    && let Some(c @ '0'..='7') = chars.peek().copied()
                {
                    digits.push(c);
                    chars.next();
                    let value = u8::from_str_radix(&digits, 8)
                        .map_err(|_| "octal replacement escape exceeds 0o377")?;
                    output.push(char::from(value));
                    continue;
                }
                digits
            }
            c if c.is_ascii_alphabetic() => {
                return Err(format!("unsupported replacement escape \\{c}"));
            }
            c => {
                output.push('\\');
                if c == '$' {
                    output.push('$');
                }
                output.push(c);
                continue;
            }
        };
        let group = if !group.is_empty() && group.bytes().all(|c| c.is_ascii_digit()) {
            let index = group.parse::<usize>().map_err(|e| e.to_string())?;
            if index >= re.captures_len() {
                return Err(format!("invalid replacement group {group:?}"));
            }
            index.to_string()
        } else {
            if !re.capture_names().flatten().any(|name| name == group) {
                return Err(format!("unknown replacement group {group:?}"));
            }
            group
        };
        write!(output, "${{{group}}}").expect("writing to String cannot fail");
    }
    Ok(output)
}

const fn replacement_literal_escape(escaped: char) -> Option<char> {
    match escaped {
        '\\' => Some('\\'),
        'a' => Some('\x07'),
        'b' => Some('\x08'),
        'f' => Some('\x0c'),
        'n' => Some('\n'),
        'r' => Some('\r'),
        't' => Some('\t'),
        'v' => Some('\x0b'),
        _ => None,
    }
}

/// Compiles a one-off [`regex::Regex`] that is deliberately **not** cached, or
/// `None` when the pattern is invalid.
///
/// Some patterns interpolate input-controlled text (for example an object name),
/// so they are effectively unique on every call. Routing those through the
/// process-wide cache would never produce a hit and would grow the cache without
/// bound on attacker-controlled input. Compile such a pattern once here, outside
/// any per-node loop, so this stays off the hot path.
pub fn compile_uncached(pattern: &str) -> Option<regex::Regex> {
    regex::Regex::new(&translate_python_syntax(pattern)).ok()
}

/// Returns a compiled [`regex::RegexSet`] for `patterns`, or `None` when any is invalid.
///
/// JSON encoding keeps the cache key unambiguous even if a pattern contains NUL.
///
/// # Panics
///
/// Panics if the cache lock is poisoned or serializing strings unexpectedly fails.
pub fn regex_set<'a, I>(patterns: I) -> Option<Arc<regex::RegexSet>>
where
    I: IntoIterator<Item = &'a str>,
{
    static CACHE: OnceLock<Cache<regex::RegexSet>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    let patterns: Vec<_> = patterns.into_iter().collect();
    let key = serde_json::to_string(&patterns).expect("strings are JSON serializable");
    lookup(cache, &key, |_| regex::RegexSet::new(&patterns).ok())
}

/// Returns a compiled backtracking matcher, or `None` when the pattern is invalid.
///
/// Used only for patterns the default engine rejects, such as those with lookaround.
///
/// A `backtrack_limit` caps the backtracking work fancy-regex will do on a single
/// match attempt, so a pathological pattern/input pair (catastrophic backtracking)
/// returns an error instead of hanging the process.
pub fn fancy(pattern: &str) -> Option<Arc<Backtracker>> {
    /// Maximum backtracking steps per match. Config lines are short, so legitimate
    /// lookaround/backreference patterns stay far below this; catastrophic backtracking
    /// hits it and bails out.
    const BACKTRACK_LIMIT: usize = 100_000;

    static CACHE: OnceLock<Cache<Backtracker>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    lookup(cache, pattern, |p| {
        let translated = translate_python_syntax(p);
        let backtracking = fancy_regex::RegexBuilder::new(&translated)
            .backtrack_limit(BACKTRACK_LIMIT)
            .build()
            .ok()?;
        Some(Backtracker {
            regex: backtracking,
            prefilter: linear_prefilter(&translated).and_then(|relaxed| regex(&relaxed)),
        })
    })
}

/// A backtracking regex paired with a linear-time necessary condition.
#[derive(Debug)]
pub struct Backtracker {
    regex: fancy_regex::Regex,
    prefilter: Option<Arc<regex::Regex>>,
}

impl Backtracker {
    /// # Errors
    ///
    /// Reports bounded-backtracking failures instead of treating them as nonmatches.
    pub fn is_match(&self, text: &str) -> Result<bool, String> {
        if let Some(prefilter) = &self.prefilter
            && !prefilter.is_match(text)
        {
            return Ok(false);
        }
        self.regex.is_match(text).map_err(|error| {
            format!(
                "regex evaluation failed for {:?}: {error}",
                self.regex.as_str()
            )
        })
    }
}

/// Relax zero-width and atomic constraints to obtain a necessary condition.
///
/// Expressions that cannot be safely relaxed are left to the backtracking engine.
fn linear_prefilter(pattern: &str) -> Option<String> {
    use fancy_regex::{Assertion, Expr};

    fn relax(expr: Expr) -> Option<Expr> {
        Some(match expr {
            Expr::LookAround(..)
            | Expr::Assertion(
                Assertion::LeftWordBoundary
                | Assertion::RightWordBoundary
                | Assertion::WordBoundary
                | Assertion::NotWordBoundary,
            ) => Expr::Empty,
            Expr::AtomicGroup(child) => Expr::Concat(vec![relax(*child)?]),
            Expr::Group(child) => Expr::Group(Box::new(relax(*child)?)),
            Expr::Concat(children) => {
                Expr::Concat(children.into_iter().map(relax).collect::<Option<_>>()?)
            }
            Expr::Alt(children) => {
                Expr::Alt(children.into_iter().map(relax).collect::<Option<_>>()?)
            }
            Expr::Repeat {
                child,
                lo,
                hi,
                greedy,
            } => Expr::Repeat {
                child: Box::new(relax(*child)?),
                lo,
                hi,
                greedy,
            },
            expr @ (Expr::Empty
            | Expr::Any { .. }
            | Expr::Literal { .. }
            | Expr::Delegate { .. }
            | Expr::Assertion(_)) => expr,
            _ => return None,
        })
    }

    let relaxed = relax(Expr::parse_tree(pattern).ok()?.expr)?;
    let mut out = String::new();
    relaxed.to_str(&mut out, 0);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiles_and_reuses_the_same_instance() {
        let first = regex(r"^interface \S+$").expect("valid pattern");
        let second = regex(r"^interface \S+$").expect("valid pattern");
        assert!(Arc::ptr_eq(&first, &second));
        assert!(first.is_match("interface Ethernet1"));
    }

    #[test]
    fn match_regex_local_reuses_compiled_patterns_and_detects_reused_addresses() {
        let pattern = String::from(r"^interface \S+$");
        let first = MatchRegex::local(&pattern).expect("valid pattern");
        let second = MatchRegex::local(&pattern).expect("valid pattern");
        match (&first, &second) {
            (MatchRegex::Linear(a), MatchRegex::Linear(b)) => assert!(Arc::ptr_eq(a, b)),
            _ => panic!("expected the linear engine"),
        }
        // Same buffer, new content: the address key must not return a stale regex.
        let mut buffer = pattern;
        buffer.replace_range(.., r"^router \S+$");
        let changed = MatchRegex::local(&buffer).expect("valid pattern");
        assert_eq!(changed.is_match("router ospf"), Ok(true));
        assert_eq!(changed.is_match("interface Ethernet1"), Ok(false));
        assert!(MatchRegex::local("(?<=x)y").is_ok());
        assert!(MatchRegex::local("(unclosed").is_err());
    }

    #[test]
    fn invalid_patterns_return_none_and_stay_cached() {
        assert!(regex("(unclosed").is_none());
        assert!(regex("(unclosed").is_none());
    }

    #[test]
    fn regex_sets_are_cached_and_keyed_on_all_patterns() {
        let first = regex_set(["^foo", "^bar"]).expect("valid patterns");
        let second = regex_set(["^foo", "^bar"]).expect("valid patterns");
        assert!(Arc::ptr_eq(&first, &second));
        assert!(first.is_match("foobar"));

        let different = regex_set(["^foo"]).expect("valid patterns");
        assert!(!Arc::ptr_eq(&first, &different));
        assert!(!different.is_match("bar"));
    }

    #[test]
    fn fancy_supports_lookaround() {
        let re = fancy(r"^foo(?!bar)").expect("valid pattern");
        assert!(re.is_match("foobaz").unwrap_or(false));
        assert!(!re.is_match("foobar").unwrap_or(true));
    }

    #[test]
    fn impossible_backtracking_match_is_rejected_without_exhausting_the_limit() {
        let re = MatchRegex::cached(r"^(?:(?=a)a+)+b$").expect("valid pattern");
        let impossible = format!("{}c", "a".repeat(128));
        assert_eq!(re.is_match(&impossible), Ok(false));
        assert_eq!(re.is_match("aaab"), Ok(true));

        let possibly_matching = MatchRegex::cached(r"^(?:(?=a)a+)+(?=c)b$").expect("valid pattern");
        let hard = format!("{}b", "a".repeat(128));
        assert!(possibly_matching.is_match(&hard).is_err());
    }

    #[test]
    fn lookaround_prefilter_only_removes_constraints() {
        let relaxed = linear_prefilter(r"^\s*template(?!\s+timeout)").unwrap();
        let prefilter = regex(&relaxed).unwrap();
        assert!(prefilter.is_match("template foo"));
        assert!(prefilter.is_match("template timeout 5"));
        assert!(!prefilter.is_match("interface Gi0"));
        assert!(linear_prefilter(r"(?<=a)b\bc(?>d|de)").is_some());
        assert!(linear_prefilter(r"(a)\1").is_none());
    }

    #[test]
    fn prefiltered_matches_agree_with_the_backtracking_engine() {
        let patterns = [
            r"^\s*template(?!\s+(?:data\s+|options\s+)?timeout)",
            r"(?i)^INTERFACE(?=\s)",
            r"(?<=vlan )\d+\b",
            r"^(\w+) \1$",
            r"^(?>a|ab)c",
            r"(?s)^a.(?=c)c$",
            r"(?i:abc)(?=d)d",
            "^a(?x)#[\n|b(?=c)c$",
            r"^a[[b](]|c(?=d)d",
        ];
        let lines = [
            "",
            "template foo",
            " template data timeout 5",
            "interface Gi0",
            "Interface\tGi0",
            "vlan 10",
            "vlan 10x",
            "abc abc",
            "abc",
            "ac",
            "a\nc",
            "ABCd",
            "bc",
            "cd",
        ];
        for pattern in patterns {
            let native = MatchRegex::cached(pattern).unwrap();
            let reference = fancy_regex::Regex::new(pattern).unwrap();
            for line in lines {
                assert_eq!(
                    native.is_match(line).unwrap(),
                    reference.is_match(line).unwrap(),
                    "{pattern:?} on {line:?}"
                );
            }
        }
    }

    #[test]
    fn cache_bounds_successes_and_failures_without_invalidating_live_references() {
        let cache = RwLock::new(HashMap::new());
        let retained = lookup(&cache, "original", |_| Some(42)).unwrap();
        for i in 0..CACHE_CAPACITY * 3 {
            lookup(&cache, &format!("pattern-{i}"), |_| {
                (i % 2 == 0).then_some(i)
            });
            assert!(cache.read().unwrap().len() <= CACHE_CAPACITY);
        }
        assert_eq!(*retained, 42);
        assert!(cache.read().unwrap().values().any(Option::is_none));
    }

    #[test]
    fn regex_set_keys_distinguish_embedded_nul_from_multiple_patterns() {
        let single = regex_set(["foo\0bar"]).unwrap();
        let multiple = regex_set(["foo", "bar"]).unwrap();
        assert!(!single.is_match("foo"));
        assert!(multiple.is_match("foo"));
    }
}
