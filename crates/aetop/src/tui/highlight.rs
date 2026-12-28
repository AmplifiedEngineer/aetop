// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Colours for a code block: comments, strings, numbers, keywords and the
//! changed lines of a diff. It reads one line at a time and is no parser, so an
//! unusual construct stays plain.

use super::markdown::{Kind, Piece};

const SLASH_LANGS: &[&str] = &[
    "rust",
    "rs",
    "js",
    "jsx",
    "javascript",
    "ts",
    "tsx",
    "typescript",
    "go",
    "java",
    "c",
    "cpp",
    "c++",
    "h",
    "cs",
    "swift",
    "kotlin",
    "scala",
    "php",
    "jsonc",
    "proto",
];
const HASH_LANGS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "shell",
    "python",
    "py",
    "ruby",
    "rb",
    "toml",
    "yaml",
    "yml",
    "nix",
    "dockerfile",
    "make",
    "makefile",
    "r",
    "perl",
];
const DASH_LANGS: &[&str] = &["sql", "lua", "haskell", "hs"];
const DATA_LANGS: &[&str] = &["json"];
const DIFF_LANGS: &[&str] = &["diff", "patch"];
const RUST_LANGS: &[&str] = &["rust", "rs"];

const SLASH_WORDS: &str = "as async await break case catch chan class const continue crate \
    default defer do dyn else enum export extends false final finally fn for from func \
    function go if impl implements import in interface let loop match mod move mut new nil \
    null override package private protected pub public ref return self Self static struct \
    super switch this throw trait true try type typeof undefined unsafe use var void where \
    while yield";
const HASH_WORDS: &str = "and as assert async await break case class continue def del do done \
    elif else end esac except export false False fi finally for from function global if import \
    in is lambda let local module None not null or pass raise return then true True try while \
    with yield";
const DASH_WORDS: &str = "and as by case create delete desc distinct drop else end from group \
    having in insert into is join left like limit local not null on or order outer return \
    select set table then union update values when where with";

const BLOCK_OPEN: &str = "/*";
const BLOCK_CLOSE: &str = "*/";
/// The longest quoted text in Rust that is a character and not a lifetime.
const RUST_CHAR: usize = 4;

/// The highlighter of one code block, which remembers an open block comment.
pub(super) struct Highlighter {
    lang: String,
    in_comment: bool,
}

impl Highlighter {
    pub(super) fn new(lang: &str) -> Highlighter {
        let lang = lang
            .split(|c: char| c.is_whitespace() || c == ',')
            .next()
            .unwrap_or_default();
        Highlighter {
            lang: lang.to_ascii_lowercase(),
            in_comment: false,
        }
    }

    fn is(&self, langs: &[&str]) -> bool {
        langs.contains(&self.lang.as_str())
    }

    pub(super) fn line(&mut self, line: &str) -> Vec<Piece> {
        if self.is(DIFF_LANGS) {
            let kind = match line.chars().next() {
                Some('+') => Kind::Added,
                Some('-') => Kind::Removed,
                Some('@') => Kind::Comment,
                _ => Kind::Text,
            };
            return vec![(kind, line.to_string())];
        }
        let (comment, words, block) = if self.is(SLASH_LANGS) {
            (Some("//"), SLASH_WORDS, true)
        } else if self.is(HASH_LANGS) {
            (Some("#"), HASH_WORDS, false)
        } else if self.is(DASH_LANGS) {
            (Some("--"), DASH_WORDS, false)
        } else if self.is(DATA_LANGS) {
            (None, HASH_WORDS, false)
        } else {
            return vec![(Kind::Text, line.to_string())];
        };
        let mut out: Vec<Piece> = Vec::new();
        let mut rest = line;
        while let Some(first) = rest.chars().next() {
            let (kind, len) = if self.in_comment {
                let end = rest.find(BLOCK_CLOSE).map(|at| at + BLOCK_CLOSE.len());
                self.in_comment = end.is_none();
                (Kind::Comment, end.unwrap_or(rest.len()))
            } else if block && rest.starts_with(BLOCK_OPEN) {
                self.in_comment = true;
                (Kind::Comment, BLOCK_OPEN.len())
            } else if comment.is_some_and(|c| rest.starts_with(c))
                // A `#` inside a word, as in `${#name}`, starts no comment.
                && (first != '#' || line[..line.len() - rest.len()].ends_with([' ', '\t'])
                    || rest.len() == line.len())
            {
                (Kind::Comment, rest.len())
            } else if let Some(len) = self.quoted(rest) {
                (Kind::Str, len)
            } else if first.is_alphanumeric() || first == '_' {
                let len = rest
                    .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .unwrap_or(rest.len());
                let word = &rest[..len];
                let lower = word.to_ascii_lowercase();
                let keyword = words
                    .split_whitespace()
                    .any(|w| w == word || (self.is(DASH_LANGS) && w == lower));
                let kind = if first.is_ascii_digit() {
                    Kind::Number
                } else if keyword {
                    Kind::Keyword
                } else {
                    Kind::Text
                };
                (kind, len)
            } else {
                (Kind::Text, first.len_utf8())
            };
            let (part, tail) = rest.split_at(len);
            match out.last_mut() {
                Some((last, text)) if *last == kind => text.push_str(part),
                _ => out.push((kind, part.to_string())),
            }
            rest = tail;
        }
        out
    }

    /// The bytes of the quoted text `rest` starts with, when it closes on this line.
    fn quoted(&self, rest: &str) -> Option<usize> {
        let quote = rest
            .chars()
            .next()
            .filter(|c| matches!(c, '"' | '\'' | '`'))?;
        let mut escaped = false;
        let (at, _) = rest.char_indices().skip(1).find(|(_, c)| {
            let closes = *c == quote && !escaped;
            escaped = *c == '\\' && !escaped;
            closes
        })?;
        let len = at + quote.len_utf8();
        let lifetime = quote == '\'' && self.is(RUST_LANGS) && len > RUST_CHAR;
        (!lifetime).then_some(len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(lang: &str, line: &str) -> Vec<(Kind, String)> {
        Highlighter::new(lang)
            .line(line)
            .into_iter()
            .filter(|(kind, _)| *kind != Kind::Text)
            .collect()
    }

    fn found(kind: Kind, text: &str) -> (Kind, String) {
        (kind, text.to_string())
    }

    #[test]
    fn a_line_of_code_colours_its_words_strings_numbers_and_comment() {
        assert_eq!(
            kinds("rust", r#"let a: &'a str = f("x\"y", 42); // why"#),
            [
                found(Kind::Keyword, "let"),
                found(Kind::Str, r#""x\"y""#),
                found(Kind::Number, "42"),
                found(Kind::Comment, "// why"),
            ]
        );
        assert_eq!(
            kinds("bash", "echo ${#name} # count"),
            [found(Kind::Comment, "# count")]
        );
        assert_eq!(
            kinds("SQL", "SELECT 1 -- one")[0],
            found(Kind::Keyword, "SELECT")
        );
    }

    #[test]
    fn a_block_comment_runs_over_lines_and_a_diff_colours_whole_lines() {
        let mut c = Highlighter::new("c");
        c.line("/* open");
        assert_eq!(
            c.line("still */ return")[0],
            found(Kind::Comment, "still */")
        );
        assert_eq!(kinds("diff", "+a"), [found(Kind::Added, "+a")]);
        assert_eq!(kinds("diff", "-a"), [found(Kind::Removed, "-a")]);
        assert!(kinds("", "let x = 1").is_empty());
    }
}
