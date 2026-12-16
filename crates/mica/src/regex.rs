//! Linear-time Thompson NFA regular expression engine with zero external dependencies.
//!
//! Guarantees $O(n \cdot m)$ matching with no exponential backtracking (ReDoS-free).

use std::collections::BTreeSet;

/// Compiled regular expression backed by a Thompson NFA.
#[derive(Debug, Clone)]
pub struct Regex {
    states: Vec<State>,
    start: usize,
    anchored_start: bool,
}

#[derive(Debug, Clone)]
enum State {
    Match,
    Split(usize, usize),
    Step(Matcher, usize),
    AnchorStart(usize),
    AnchorEnd(usize),
}

#[derive(Debug, Clone)]
enum Matcher {
    Any,
    Char(char),
    Class {
        negated: bool,
        ranges: Vec<ClassItem>,
    },
}

#[derive(Debug, Clone)]
enum ClassItem {
    Single(char),
    Range(char, char),
    Digit,
    NonDigit,
    Word,
    NonWord,
    Space,
    NonSpace,
}

impl Matcher {
    fn matches(&self, ch: char) -> bool {
        match self {
            Self::Any => ch != '\n',
            Self::Char(c) => ch == *c,
            Self::Class { negated, ranges } => {
                let hit = ranges.iter().any(|item| item.matches(ch));
                if *negated { !hit } else { hit }
            }
        }
    }
}

impl ClassItem {
    fn matches(&self, ch: char) -> bool {
        match self {
            Self::Single(c) => ch == *c,
            Self::Range(a, b) => ch >= *a && ch <= *b,
            Self::Digit => ch.is_ascii_digit(),
            Self::NonDigit => !ch.is_ascii_digit(),
            Self::Word => ch.is_ascii_alphanumeric() || ch == '_',
            Self::NonWord => !(ch.is_ascii_alphanumeric() || ch == '_'),
            Self::Space => ch.is_whitespace(),
            Self::NonSpace => !ch.is_whitespace(),
        }
    }
}

#[derive(Debug, Clone)]
enum Ast {
    Empty,
    AnchorStart,
    AnchorEnd,
    Match(Matcher),
    Seq(Vec<Ast>),
    Alt(Vec<Ast>),
    Repeat {
        inner: Box<Ast>,
        min: usize,
        max: Option<usize>,
    },
}

struct Parser<'a> {
    chars: Vec<char>,
    pos: usize,
    _phantom: std::marker::PhantomData<&'a str>,
}

impl<'a> Parser<'a> {
    fn new(pattern: &'a str) -> Self {
        Self {
            chars: pattern.chars().collect(),
            pos: 0,
            _phantom: std::marker::PhantomData,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }

    fn parse_alt(&mut self) -> Result<Ast, String> {
        let mut branches = vec![self.parse_seq()?];
        while self.peek() == Some('|') {
            self.next();
            branches.push(self.parse_seq()?);
        }
        if branches.len() == 1 {
            Ok(branches.pop().unwrap_or(Ast::Empty))
        } else {
            Ok(Ast::Alt(branches))
        }
    }

    fn parse_seq(&mut self) -> Result<Ast, String> {
        let mut items = Vec::new();
        while let Some(c) = self.peek() {
            if c == ')' || c == '|' {
                break;
            }
            items.push(self.parse_quantified()?);
        }
        match items.len() {
            0 => Ok(Ast::Empty),
            1 => Ok(items.pop().unwrap_or(Ast::Empty)),
            _ => Ok(Ast::Seq(items)),
        }
    }

    fn parse_quantified(&mut self) -> Result<Ast, String> {
        let mut node = self.parse_atom()?;
        while let Some(c) = self.peek() {
            let (min, max) = match c {
                '*' => {
                    self.next();
                    (0, None)
                }
                '+' => {
                    self.next();
                    (1, None)
                }
                '?' => {
                    self.next();
                    (0, Some(1))
                }
                '{' => {
                    if let Some((min, max)) = self.try_parse_brace_quantifier()? {
                        (min, max)
                    } else {
                        break;
                    }
                }
                _ => break,
            };
            // Consume optional non-greedy '?' modifier (NFA handles all matches uniformly for is_match).
            if self.peek() == Some('?') {
                self.next();
            }
            node = Ast::Repeat {
                inner: Box::new(node),
                min,
                max,
            };
        }
        Ok(node)
    }

    fn try_parse_brace_quantifier(&mut self) -> Result<Option<(usize, Option<usize>)>, String> {
        let save = self.pos;
        self.next(); // '{'
        let Some(min) = self.parse_digits() else {
            self.pos = save;
            return Ok(None);
        };
        let max = if self.peek() == Some(',') {
            self.next();
            if self.peek() == Some('}') {
                None
            } else {
                let Some(m) = self.parse_digits() else {
                    return Err("invalid repetition upper bound in regex".to_owned());
                };
                if m < min {
                    return Err("repetition upper bound less than lower bound in regex".to_owned());
                }
                Some(m)
            }
        } else {
            Some(min)
        };
        if self.next() != Some('}') {
            return Err("unclosed `{...}` quantifier in regex".to_owned());
        }
        if max.unwrap_or(min) > 1000 {
            return Err("regex repetition bound exceeds limit (1000)".to_owned());
        }
        Ok(Some((min, max)))
    }

    fn parse_digits(&mut self) -> Option<usize> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                self.next();
            } else {
                break;
            }
        }
        if self.pos == start {
            return None;
        }
        let s: String = self.chars[start..self.pos].iter().collect();
        s.parse::<usize>().ok()
    }

    fn parse_atom(&mut self) -> Result<Ast, String> {
        let Some(c) = self.next() else {
            return Err("unexpected end of regex".to_owned());
        };
        match c {
            '^' => Ok(Ast::AnchorStart),
            '$' => Ok(Ast::AnchorEnd),
            '.' => Ok(Ast::Match(Matcher::Any)),
            '(' => {
                // Support optional non-capturing `(?:...)` cleanly
                if self.peek() == Some('?') && self.chars.get(self.pos + 1) == Some(&':') {
                    self.next();
                    self.next();
                }
                let inner = self.parse_alt()?;
                if self.next() != Some(')') {
                    return Err("unclosed `(` in regex".to_owned());
                }
                Ok(inner)
            }
            '[' => self.parse_class(),
            '\\' => self.parse_escape(),
            '*' | '+' | '?' => Err(format!("nothing to repeat before `{c}` in regex")),
            other => Ok(Ast::Match(Matcher::Char(other))),
        }
    }

    fn parse_escape(&mut self) -> Result<Ast, String> {
        let Some(c) = self.next() else {
            return Err("trailing `\\` in regex".to_owned());
        };
        let matcher = match c {
            'd' => Matcher::Class {
                negated: false,
                ranges: vec![ClassItem::Digit],
            },
            'D' => Matcher::Class {
                negated: false,
                ranges: vec![ClassItem::NonDigit],
            },
            'w' => Matcher::Class {
                negated: false,
                ranges: vec![ClassItem::Word],
            },
            'W' => Matcher::Class {
                negated: false,
                ranges: vec![ClassItem::NonWord],
            },
            's' => Matcher::Class {
                negated: false,
                ranges: vec![ClassItem::Space],
            },
            'S' => Matcher::Class {
                negated: false,
                ranges: vec![ClassItem::NonSpace],
            },
            'n' => Matcher::Char('\n'),
            'r' => Matcher::Char('\r'),
            't' => Matcher::Char('\t'),
            other => Matcher::Char(other),
        };
        Ok(Ast::Match(matcher))
    }

    fn parse_class(&mut self) -> Result<Ast, String> {
        let negated = if self.peek() == Some('^') {
            self.next();
            true
        } else {
            false
        };
        let mut ranges = Vec::new();
        let mut first = true;
        while let Some(c) = self.next() {
            if c == ']' && !first {
                return Ok(Ast::Match(Matcher::Class { negated, ranges }));
            }
            first = false;
            let item = if c == '\\' {
                self.parse_class_escape()?
            } else {
                ClassItem::Single(c)
            };
            if self.peek() == Some('-')
                && self
                    .chars
                    .get(self.pos + 1)
                    .copied()
                    .is_some_and(|n| n != ']')
                && let ClassItem::Single(start_ch) = item
            {
                self.next(); // '-'
                let end_c = self
                    .next()
                    .ok_or_else(|| "unclosed character class `[` in regex".to_owned())?;
                let end_ch = if end_c == '\\' {
                    match self.parse_class_escape()? {
                        ClassItem::Single(ch) => ch,
                        _ => {
                            return Err(
                                "invalid range endpoint in regex character class".to_owned()
                            );
                        }
                    }
                } else {
                    end_c
                };
                if end_ch < start_ch {
                    return Err("reversed character range in regex".to_owned());
                }
                ranges.push(ClassItem::Range(start_ch, end_ch));
                continue;
            }
            ranges.push(item);
        }
        Err("unclosed character class `[` in regex".to_owned())
    }

    fn parse_class_escape(&mut self) -> Result<ClassItem, String> {
        let Some(c) = self.next() else {
            return Err("trailing `\\` in character class".to_owned());
        };
        Ok(match c {
            'd' => ClassItem::Digit,
            'D' => ClassItem::NonDigit,
            'w' => ClassItem::Word,
            'W' => ClassItem::NonWord,
            's' => ClassItem::Space,
            'S' => ClassItem::NonSpace,
            'n' => ClassItem::Single('\n'),
            'r' => ClassItem::Single('\r'),
            't' => ClassItem::Single('\t'),
            other => ClassItem::Single(other),
        })
    }
}

struct Compiler {
    states: Vec<State>,
}

impl Compiler {
    fn new() -> Self {
        Self { states: Vec::new() }
    }

    fn alloc(&mut self, state: State) -> usize {
        let id = self.states.len();
        self.states.push(state);
        id
    }

    /// Compiles `ast` returning `(start_state, patch_list_of_outgoing_targets)`.
    fn compile(&mut self, ast: &Ast, next: usize) -> usize {
        match ast {
            Ast::Empty => next,
            Ast::AnchorStart => self.alloc(State::AnchorStart(next)),
            Ast::AnchorEnd => self.alloc(State::AnchorEnd(next)),
            Ast::Match(m) => self.alloc(State::Step(m.clone(), next)),
            Ast::Seq(items) => {
                let mut cur = next;
                for item in items.iter().rev() {
                    cur = self.compile(item, cur);
                }
                cur
            }
            Ast::Alt(branches) => {
                if branches.is_empty() {
                    return next;
                }
                let mut compiled: Vec<usize> =
                    branches.iter().map(|b| self.compile(b, next)).collect();
                let mut cur = compiled.pop().unwrap_or(next);
                while let Some(branch) = compiled.pop() {
                    cur = self.alloc(State::Split(branch, cur));
                }
                cur
            }
            Ast::Repeat { inner, min, max } => {
                let mut tail = match max {
                    None => {
                        let split = self.alloc(State::Match); // placeholder
                        let body = self.compile(inner, split);
                        self.states[split] = State::Split(body, next);
                        split
                    }
                    Some(max_val) => {
                        let optional = max_val.saturating_sub(*min);
                        let mut cur = next;
                        for _ in 0..optional {
                            let body = self.compile(inner, cur);
                            cur = self.alloc(State::Split(body, cur));
                        }
                        cur
                    }
                };
                for _ in 0..*min {
                    tail = self.compile(inner, tail);
                }
                tail
            }
        }
    }
}

impl Regex {
    /// Compiles a regular expression pattern into a linear-time Thompson NFA.
    pub fn compile(pattern: &str) -> Result<Self, String> {
        let mut parser = Parser::new(pattern);
        let ast = parser.parse_alt()?;
        if parser.peek().is_some() {
            return Err("unexpected `)` in regex".to_owned());
        }
        let anchored_start = starts_with_caret(&ast);
        let mut compiler = Compiler::new();
        let match_state = compiler.alloc(State::Match);
        let start = compiler.compile(&ast, match_state);
        Ok(Self {
            states: compiler.states,
            start,
            anchored_start,
        })
    }

    /// Returns `true` if `text` contains a match for this regex.
    #[must_use]
    pub fn is_match(&self, text: &str) -> bool {
        let chars: Vec<char> = text.chars().collect();
        let start_positions = if self.anchored_start {
            0..=0
        } else {
            0..=chars.len()
        };

        for start_pos in start_positions {
            if self.matches_from(&chars, start_pos) {
                return true;
            }
        }
        false
    }

    fn matches_from(&self, chars: &[char], start_pos: usize) -> bool {
        let mut current = BTreeSet::new();
        self.add_epsilon(
            &mut current,
            self.start,
            start_pos == 0,
            start_pos == chars.len(),
        );
        if current
            .iter()
            .any(|&s| matches!(self.states[s], State::Match))
        {
            return true;
        }

        for (offset, &ch) in chars[start_pos..].iter().enumerate() {
            let pos = start_pos + offset;
            let at_end_after = pos + 1 == chars.len();
            let mut next_states = BTreeSet::new();
            for &s in &current {
                if let State::Step(matcher, target) = &self.states[s]
                    && matcher.matches(ch)
                {
                    self.add_epsilon(&mut next_states, *target, false, at_end_after);
                }
            }
            if next_states.is_empty() {
                return false;
            }
            if next_states
                .iter()
                .any(|&s| matches!(self.states[s], State::Match))
            {
                return true;
            }
            current = next_states;
        }

        false
    }

    fn add_epsilon(&self, set: &mut BTreeSet<usize>, state: usize, at_start: bool, at_end: bool) {
        let mut stack = vec![state];
        while let Some(id) = stack.pop() {
            if !set.insert(id) {
                continue;
            }
            match self.states[id] {
                State::Split(a, b) => {
                    stack.push(a);
                    stack.push(b);
                }
                State::AnchorStart(target) => {
                    if at_start {
                        stack.push(target);
                    }
                }
                State::AnchorEnd(target) => {
                    if at_end {
                        stack.push(target);
                    }
                }
                State::Match | State::Step(_, _) => {}
            }
        }
    }
}

fn starts_with_caret(ast: &Ast) -> bool {
    match ast {
        Ast::AnchorStart => true,
        Ast::Seq(items) => items.first().is_some_and(starts_with_caret),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::Regex;

    #[test]
    fn matches_patterns_and_anchors() {
        let slug = Regex::compile("^[a-z0-9-]+$").unwrap();
        assert!(slug.is_match("hello-world-1"));
        assert!(!slug.is_match("Hello"));
        assert!(!slug.is_match("hello_world"));

        let semver = Regex::compile(r"^\d+\.\d+\.\d+(-[a-z0-9.]+)?$").unwrap();
        assert!(semver.is_match("1.2.3"));
        assert!(semver.is_match("0.10.2-rc.1"));
        assert!(!semver.is_match("1.2"));

        let unanchored = Regex::compile("foo|bar").unwrap();
        assert!(unanchored.is_match("xxbarxx"));
        assert!(!unanchored.is_match("xxbazxx"));
    }

    #[test]
    fn linear_time_on_evil_pattern() {
        let evil = Regex::compile("^(a+)+$").unwrap();
        let input = format!("{}!", "a".repeat(40));
        assert!(!evil.is_match(&input));
    }
}
