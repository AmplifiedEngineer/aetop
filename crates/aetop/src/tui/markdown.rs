// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The Markdown of a message, cut into rows of styled pieces that fit a width.
//! A line break stays a line break, and HTML tags stay on the screen as text.

use super::highlight::Highlighter;
use aekit::tui::ratatui::text::Span;
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

/// What a piece of text is, which decides how it is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Text,
    Strong,
    Emphasis,
    Struck,
    Code,
    Heading,
    /// Marks around the text: list bullets, quote bars, table rules, addresses.
    Quiet,
    Keyword,
    Str,
    Number,
    Comment,
    Added,
    Removed,
}

pub(super) type Piece = (Kind, String);
/// One row of the screen.
pub(super) type Row = Vec<Piece>;

const TAB: &str = "    ";
const CODE_INDENT: &str = "  ";
const QUOTE_BAR: &str = "\u{2502} ";
const BULLET: &str = "\u{2022} ";
const COLUMN_BAR: &str = " \u{2502} ";
const RULE: char = '\u{2500}';
/// The language of a fenced block that is drawn as a chart.
const MERMAID: &str = "mermaid";
/// A longer chart stays as its source, since drawing it takes too long.
const MAX_CHART_BYTES: usize = 4096;
const RULE_CROSS: &str = "\u{2500}\u{253c}\u{2500}";

/// The characters of `text` that are safe to print. A transcript may hold the
/// raw output of a program, and an escape sequence must not reach the terminal.
fn printable(text: &str) -> String {
    text.replace('\t', TAB)
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}

fn width_of(text: &str) -> usize {
    Span::raw(text).width()
}

fn row_width(row: &[Piece]) -> usize {
    row.iter().map(|(_, t)| width_of(t)).sum()
}

fn push(row: &mut Row, kind: Kind, text: &str) {
    match row.last_mut() {
        Some((last, t)) if *last == kind => t.push_str(text),
        _ if text.is_empty() => {}
        _ => row.push((kind, text.to_string())),
    }
}

fn trim_end(mut row: Row) -> Row {
    while let Some((_, text)) = row.last_mut() {
        text.truncate(text.trim_end().len());
        if !text.is_empty() {
            break;
        }
        row.pop();
    }
    row
}

/// Cuts `pieces` into rows of at most `width` columns, between words where it
/// can. The first row starts with `first` and the others with `rest`.
pub(super) fn wrap(pieces: &[Piece], first: &[Piece], rest: &[Piece], width: usize) -> Vec<Row> {
    let width = width.max(1);
    let fits = |prefix: &[Piece]| {
        if row_width(prefix) * 2 < width {
            prefix.to_vec()
        } else {
            Vec::new()
        }
    };
    let (first, rest) = (fits(first), fits(rest));
    // A word may change style inside, such as `code` before a full stop.
    let mut words: Vec<Row> = vec![Vec::new()];
    for (kind, text) in pieces {
        for part in text.split_inclusive(' ') {
            if let Some(word) = words.last_mut() {
                push(word, *kind, &printable(part));
            }
            if part.ends_with(' ') {
                words.push(Vec::new());
            }
        }
    }
    let mut out = Vec::new();
    let mut used = row_width(&first);
    let mut row = first;
    let mut start = used;
    for word in words {
        let cells = row_width(&trim_end(word.clone()));
        if used + cells > width && used > start {
            out.push(trim_end(std::mem::replace(&mut row, rest.clone())));
            used = row_width(&rest);
            start = used;
        }
        if used + cells <= width {
            used += row_width(&word);
            for (kind, text) in word {
                push(&mut row, kind, &text);
            }
            continue;
        }
        // A word longer than a row, such as a path or an address.
        for (kind, text) in word {
            for c in text.chars() {
                let mut bytes = [0; 4];
                let c = c.encode_utf8(&mut bytes);
                if used + width_of(c) > width && used > start {
                    out.push(std::mem::replace(&mut row, rest.clone()));
                    used = row_width(&rest);
                    start = used;
                }
                push(&mut row, kind, c);
                used += width_of(c);
            }
        }
    }
    out.push(trim_end(row));
    out
}

/// Cuts a line of code at `width`, keeping every space.
fn cut(pieces: &[Piece], prefix: &[Piece], width: usize) -> Vec<Row> {
    let mut out = Vec::new();
    let mut row = prefix.to_vec();
    let mut used = row_width(prefix);
    let start = used;
    for (kind, text) in pieces {
        for c in text.chars() {
            let mut bytes = [0; 4];
            let c = c.encode_utf8(&mut bytes);
            if used + width_of(c) > width && used > start {
                out.push(std::mem::replace(&mut row, prefix.to_vec()));
                used = start;
            }
            push(&mut row, *kind, c);
            used += width_of(c);
        }
    }
    out.push(row);
    out
}

/// A table with its columns lined up. The widest columns give up room first,
/// and a cell that no longer fits takes more rows.
fn table(cells: &[Vec<Row>], prefix: &[Piece], width: usize) -> Vec<Row> {
    let columns = cells.iter().map(Vec::len).max().unwrap_or(0);
    let mut widths: Vec<usize> = (0..columns)
        .map(|i| {
            let widest = cells.iter().filter_map(|r| r.get(i)).map(|c| row_width(c));
            widest.max().unwrap_or(0).max(1)
        })
        .collect();
    let room = width.saturating_sub(row_width(prefix) + columns.saturating_sub(1) * 3);
    while widths.iter().sum::<usize>() > room {
        match widths.iter_mut().max_by_key(|w| **w) {
            Some(w) if *w > 1 => *w -= 1,
            _ => break,
        }
    }
    let mut out = Vec::new();
    for (n, cells) in cells.iter().enumerate() {
        let wrapped: Vec<Vec<Row>> = widths
            .iter()
            .enumerate()
            .map(|(i, w)| wrap(cells.get(i).map_or(&[][..], Vec::as_slice), &[], &[], *w))
            .collect();
        let height = wrapped.iter().map(Vec::len).max().unwrap_or(0);
        for line in 0..height {
            let mut row = prefix.to_vec();
            for (i, w) in widths.iter().enumerate() {
                if i > 0 {
                    push(&mut row, Kind::Quiet, COLUMN_BAR);
                }
                let cell = wrapped[i].get(line).cloned().unwrap_or_default();
                let pad = w.saturating_sub(row_width(&cell));
                for (kind, text) in cell {
                    push(&mut row, kind, &text);
                }
                push(&mut row, Kind::Text, &" ".repeat(pad));
            }
            out.push(trim_end(row));
        }
        // The head row.
        if n == 0 {
            let rules: Vec<String> = widths.iter().map(|w| RULE.to_string().repeat(*w)).collect();
            let mut row = prefix.to_vec();
            push(&mut row, Kind::Quiet, &rules.join(RULE_CROSS));
            out.push(row);
        }
    }
    // A window too narrow for the columns still shows the start of each row.
    out.into_iter()
        .flat_map(|row| cut(&row, &[], width).into_iter().take(1))
        .collect()
}

#[derive(Default)]
struct Builder {
    width: usize,
    out: Vec<Row>,
    /// The inline text of the block being read.
    text: Row,
    styles: Vec<Kind>,
    quotes: usize,
    /// The number of the next item of each open list, `None` for bullets.
    lists: Vec<Option<u64>>,
    /// The mark of an item whose first row is still to come.
    marker: Option<String>,
    /// The columns of the marks of the open items.
    indents: Vec<usize>,
    code: Option<Highlighter>,
    /// The source of a Mermaid block that is being read.
    chart: Option<String>,
    table: Option<Vec<Vec<Row>>>,
    link: Option<(String, String)>,
}

impl Builder {
    /// The quote bars and the indent in front of a row.
    fn prefix(&self, marker: Option<&str>) -> Row {
        let mut row = Vec::new();
        push(&mut row, Kind::Quiet, &QUOTE_BAR.repeat(self.quotes));
        let indent: usize = self.indents.iter().sum();
        match marker {
            Some(mark) => {
                let outer = indent.saturating_sub(width_of(mark));
                push(&mut row, Kind::Text, &" ".repeat(outer));
                push(&mut row, Kind::Quiet, mark);
            }
            None => push(&mut row, Kind::Text, &" ".repeat(indent)),
        }
        row
    }

    fn flush(&mut self) {
        if self.table.is_some() || (self.text.is_empty() && self.marker.is_none()) {
            return;
        }
        let marker = self.marker.take();
        let first = self.prefix(marker.as_deref());
        let rest = self.prefix(None);
        let text = std::mem::take(&mut self.text);
        self.out.extend(wrap(&text, &first, &rest, self.width));
    }

    /// Ends the text before a new block and leaves a blank row between blocks
    /// outside a list.
    fn block(&mut self) {
        self.flush();
        if self.lists.is_empty() && self.out.last().is_some_and(|r| !r.is_empty()) {
            self.out.push(Vec::new());
        }
    }

    fn add(&mut self, kind: Option<Kind>, text: &str) {
        if let Some((_, shown)) = &mut self.link {
            shown.push_str(text);
        }
        let kind = kind
            .or_else(|| self.styles.last().copied())
            .unwrap_or(Kind::Text);
        push(&mut self.text, kind, text);
    }

    fn code_line(&mut self, line: &str) {
        let Some(highlighter) = &mut self.code else {
            return;
        };
        let pieces = highlighter.line(&printable(line));
        let mut prefix = self.prefix(None);
        push(&mut prefix, Kind::Text, CODE_INDENT);
        self.out.extend(cut(&pieces, &prefix, self.width));
    }

    /// Draws a Mermaid chart, or shows its source when it cannot be drawn or
    /// does not fit.
    fn chart(&mut self, source: &str) {
        let mut prefix = self.prefix(None);
        push(&mut prefix, Kind::Text, CODE_INDENT);
        let room = self.width.saturating_sub(row_width(&prefix));
        let drawn = (source.len() <= MAX_CHART_BYTES)
            .then(|| mermaid_text::render_with_width(source, Some(room)).ok())
            .flatten()
            .filter(|chart| chart.lines().all(|l| width_of(l.trim_end()) <= room));
        for line in drawn.as_deref().unwrap_or(source).trim_end().lines() {
            let text = printable(line.trim_end());
            self.out
                .extend(cut(&[(Kind::Text, text)], &prefix, self.width));
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => {
                // The first paragraph of an item goes on the row of its mark.
                if self.marker.is_none() {
                    self.block();
                }
            }
            Tag::Heading { .. } => {
                self.block();
                self.styles.push(Kind::Heading);
            }
            Tag::CodeBlock(kind) => {
                self.block();
                let lang = match &kind {
                    CodeBlockKind::Fenced(lang) => lang.as_ref(),
                    CodeBlockKind::Indented => "",
                };
                if lang.trim() == MERMAID {
                    self.chart = Some(String::new());
                } else {
                    self.code = Some(Highlighter::new(lang));
                }
            }
            Tag::BlockQuote(_) => {
                self.block();
                self.quotes += 1;
            }
            Tag::List(from) => {
                self.block();
                self.lists.push(from);
            }
            Tag::Item => {
                self.flush();
                let mark = match self.lists.last_mut() {
                    Some(Some(n)) => {
                        let mark = format!("{n}. ");
                        *n += 1;
                        mark
                    }
                    _ => BULLET.to_string(),
                };
                self.indents.push(width_of(&mark));
                self.marker = Some(mark);
            }
            Tag::Table(_) => {
                self.block();
                self.table = Some(Vec::new());
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some(table) = &mut self.table {
                    table.push(Vec::new());
                }
            }
            Tag::Emphasis => self.styles.push(Kind::Emphasis),
            Tag::Strong => self.styles.push(Kind::Strong),
            Tag::Strikethrough => self.styles.push(Kind::Struck),
            Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                self.link = Some((dest_url.to_string(), String::new()));
            }
            Tag::HtmlBlock => self.block(),
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => self.flush(),
            TagEnd::Heading(_) => {
                self.flush();
                self.styles.pop();
            }
            TagEnd::CodeBlock => {
                self.code = None;
                if let Some(source) = self.chart.take() {
                    self.chart(&source);
                }
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.quotes = self.quotes.saturating_sub(1);
            }
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
            }
            TagEnd::Item => {
                self.flush();
                self.indents.pop();
            }
            TagEnd::TableCell => {
                let cell = std::mem::take(&mut self.text);
                if let Some(row) = self.table.as_mut().and_then(|t| t.last_mut()) {
                    row.push(cell);
                }
            }
            TagEnd::Table => {
                if let Some(cells) = self.table.take() {
                    let prefix = self.prefix(None);
                    self.out.extend(table(&cells, &prefix, self.width));
                }
            }
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                self.styles.pop();
            }
            TagEnd::Link | TagEnd::Image => {
                if let Some((url, shown)) = self.link.take() {
                    if url != shown && !url.is_empty() {
                        self.add(Some(Kind::Quiet), &format!(" ({url})"));
                    }
                }
            }
            _ => {}
        }
    }

    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) if self.chart.is_some() => {
                if let Some(chart) = &mut self.chart {
                    chart.push_str(&text);
                }
            }
            Event::Text(text) if self.code.is_some() => {
                for line in text.lines() {
                    self.code_line(line);
                }
            }
            Event::Text(text) | Event::InlineHtml(text) => self.add(None, &text),
            Event::Code(text) => self.add(Some(Kind::Code), &text),
            Event::Html(html) => {
                for line in html.lines() {
                    self.add(None, line);
                    self.flush();
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if self.table.is_none() {
                    self.flush();
                }
            }
            Event::Rule => {
                self.block();
                let line = RULE.to_string().repeat(self.width);
                self.out.push(vec![(Kind::Quiet, line)]);
            }
            Event::TaskListMarker(done) => {
                self.add(Some(Kind::Quiet), if done { "[x] " } else { "[ ] " });
            }
            _ => {}
        }
    }
}

/// The rows of one message at `width` columns.
pub(super) fn rows(markdown: &str, width: usize) -> Vec<Row> {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut builder = Builder {
        width: width.max(1),
        ..Builder::default()
    };
    for event in Parser::new_ext(markdown, options) {
        builder.event(event);
    }
    builder.flush();
    builder.out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(markdown: &str, width: usize) -> Vec<String> {
        rows(markdown, width)
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect())
            .collect()
    }

    fn plain(line: &str, width: usize) -> Vec<String> {
        wrap(&[(Kind::Text, line.to_string())], &[], &[], width)
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect())
            .collect()
    }

    #[test]
    fn a_line_wraps_between_words_and_a_long_word_is_cut() {
        assert_eq!(plain("one two three", 8), ["one two", "three"]);
        assert_eq!(plain("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(plain("", 4), [""]);
        for width in 1..12 {
            for row in plain("ab \u{4f60}\u{597d}\u{4f60} a/very/long/path x", width) {
                assert!(width_of(&row) <= width.max(2), "{width}: {row:?}");
            }
        }
    }

    #[test]
    fn an_escape_sequence_never_reaches_the_terminal() {
        assert_eq!(plain("\u{1b}[31mred\u{7}\tx", 40), ["[31mred    x"]);
        assert_eq!(text("```\n\u{1b}[31mred\n```", 40), ["  [31mred"]);
    }

    #[test]
    fn marks_become_styles_and_line_breaks_stay() {
        let out = rows("# Title\n**bold** and `code`.\nnext", 40);

        assert_eq!(out[0], [(Kind::Heading, "Title".to_string())]);
        assert_eq!(out[2][0], (Kind::Strong, "bold".to_string()));
        assert_eq!(out[2][2], (Kind::Code, "code".to_string()));
        assert_eq!(out[3], [(Kind::Text, "next".to_string())]);
    }

    #[test]
    fn lists_quotes_and_links_keep_their_shape() {
        assert_eq!(
            text("- one two three\n  1. in\n- [x] done", 12),
            [
                "\u{2022} one two",
                "  three",
                "  1. in",
                "\u{2022} [x] done"
            ]
        );
        assert_eq!(text("> said", 20), ["\u{2502} said"]);
        assert_eq!(text("[a](http://b)", 30), ["a (http://b)"]);
    }

    #[test]
    fn tags_in_a_prompt_stay_on_the_screen() {
        assert_eq!(
            text("<note>\nkeep me\n</note>", 30),
            ["<note>", "keep me", "</note>"]
        );
        assert_eq!(text("use Vec<String> here", 30), ["use Vec<String> here"]);
    }

    #[test]
    fn a_mermaid_block_is_drawn_and_one_that_cannot_be_stays_as_source() {
        let drawn = text("```mermaid\nflowchart TD\n  A[Start] --> B[Stop]\n```", 60);
        let broken = text("```mermaid\nnot a chart\n```", 60);

        assert!(drawn.iter().any(|r| r.contains('\u{250c}')), "{drawn:?}");
        assert!(drawn.iter().any(|r| r.contains("Stop")), "{drawn:?}");
        assert!(!drawn.iter().any(|r| r.contains("-->")), "{drawn:?}");
        assert_eq!(broken, ["  not a chart"]);
    }

    #[test]
    fn a_table_lines_up_and_wraps_its_widest_column() {
        let table = "| S | Content |\n|---|---|\n| 1 | alpha beta gamma |";

        assert_eq!(
            text(table, 40),
            [
                "S \u{2502} Content",
                "\u{2500}\u{2500}\u{253c}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}",
                "1 \u{2502} alpha beta gamma",
            ]
        );
        assert_eq!(text(table, 14)[3], "  \u{2502} gamma");
        for width in 1..20 {
            for row in text(table, width) {
                assert!(width_of(&row) <= width.max(2), "{width}: {row:?}");
            }
        }
    }
}
