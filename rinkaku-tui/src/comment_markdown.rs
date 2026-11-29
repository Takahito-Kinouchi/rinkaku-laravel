//! Renders a review comment's Markdown for the terminal (ADR 0100): the
//! markup becomes styling, not text to read past. Output is plain data —
//! [`CommentLine`]s of styled [`Segment`]s — so `crate::diff_shape` can count
//! rows and `crate::ui::diff_pane` can draw them from the same value.

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

/// How many lines of a fenced code block are drawn before the rest folds
/// into `…+N lines`.
pub const MAX_CODE_BLOCK_LINES: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegmentStyle {
    Plain,
    Bold,
    Code,
    Dim,
    Link,
    Removed,
    Added,
    /// The `❝`/`▸`/`▾` marks a thread line starts with.
    Mark,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub text: String,
    pub style: SegmentStyle,
}

impl Segment {
    fn new(text: impl Into<String>, style: SegmentStyle) -> Self {
        Self {
            text: text.into(),
            style,
        }
    }
}

/// What a rendered line is, for the folded gist ([`gist`]) to pick from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Text,
    Quote,
    Code,
    Suggestion,
}

/// One logical line of a rendered comment; `crate::ui` wraps it to the
/// pane width like any other diff-pane line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentLine {
    pub kind: LineKind,
    pub segments: Vec<Segment>,
}

impl CommentLine {
    fn text(&self) -> String {
        self.segments
            .iter()
            .map(|segment| segment.text.as_str())
            .collect()
    }

    fn indented(mut self, indent: &str) -> Self {
        self.segments
            .insert(0, Segment::new(indent, SegmentStyle::Plain));
        self
    }
}

/// Renders `body`. `commented_lines` are the diff lines the comment is
/// attached to, which a ```` ```suggestion ```` block replaces: they are
/// drawn as the `-` side of the suggestion's diff.
pub fn render_body(body: &str, commented_lines: &[String]) -> Vec<CommentLine> {
    let mut renderer = Renderer::default();
    let options =
        Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES;
    for event in Parser::new_ext(body, options) {
        renderer.event(event, commented_lines);
    }
    renderer.finish()
}

/// The folded one-line summary of `body` (ADR 0100): the first line that is
/// neither a quote of someone else nor blank, or a label when the body is
/// only code, plus how many more lines the full rendering has.
pub fn gist(body: &str, commented_lines: &[String]) -> (Vec<Segment>, usize) {
    let lines = render_body(body, commented_lines);
    let total = lines.len();
    if let Some(line) = lines
        .iter()
        .find(|line| line.kind == LineKind::Text && !line.text().trim().is_empty())
    {
        let segments = line
            .segments
            .iter()
            .cloned()
            .skip_while(|segment| segment.text.trim().is_empty())
            .collect();
        return (segments, total.saturating_sub(1));
    }
    let suggestion = lines
        .iter()
        .filter(|line| line.kind == LineKind::Suggestion)
        .count();
    let label = if suggestion > 0 {
        format!("[suggestion] {}", plural(suggestion, "line"))
    } else {
        format!("[code] {}", plural(total, "line"))
    };
    (vec![Segment::new(label, SegmentStyle::Dim)], 0)
}

pub(crate) fn plural(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

#[derive(Default)]
struct Renderer {
    lines: Vec<CommentLine>,
    current: Option<CommentLine>,
    /// Each open list's next number (`None` for a bullet list).
    lists: Vec<Option<u64>>,
    /// The marker the next line of the current item starts with.
    pending_marker: Option<String>,
    quote_depth: usize,
    bold: usize,
    link: usize,
    in_image: bool,
    heading: bool,
    code: Option<(String, String)>,
    table_cell_open: bool,
}

impl Renderer {
    fn event(&mut self, event: Event<'_>, commented_lines: &[String]) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag, commented_lines),
            Event::Text(text) => {
                if let Some((_, buffer)) = &mut self.code {
                    buffer.push_str(&text);
                } else if !self.in_image {
                    self.push_text(&text);
                }
            }
            Event::Code(code) => {
                self.ensure_line();
                self.push(Segment::new(code.to_string(), SegmentStyle::Code));
            }
            Event::SoftBreak => self.push_text(" "),
            Event::HardBreak => {
                self.flush();
                self.pending_marker = Some(self.continuation_indent());
            }
            Event::TaskListMarker(done) => {
                self.pending_marker = Some(if done { "[x] " } else { "[ ] " }.to_string());
            }
            Event::Rule => {
                self.flush();
                self.lines.push(CommentLine {
                    kind: LineKind::Text,
                    segments: vec![Segment::new("───", SegmentStyle::Dim)],
                });
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                let text = strip_tags(&html);
                if !text.trim().is_empty() {
                    self.push_text(text.trim());
                }
            }
            Event::FootnoteReference(_) | Event::InlineMath(_) | Event::DisplayMath(_) => {}
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => {}
            Tag::Heading { .. } => {
                self.flush();
                self.heading = true;
            }
            Tag::BlockQuote(_) => {
                self.flush();
                self.quote_depth += 1;
            }
            Tag::CodeBlock(kind) => {
                self.flush();
                let lang = match kind {
                    CodeBlockKind::Fenced(lang) => {
                        lang.split_whitespace().next().unwrap_or("").to_string()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                self.code = Some((lang, String::new()));
            }
            Tag::List(start) => {
                self.flush();
                self.lists.push(start);
            }
            Tag::Item => {
                self.flush();
                let marker = match self.lists.last_mut() {
                    Some(Some(number)) => {
                        let marker = format!("{number}. ");
                        *number += 1;
                        marker
                    }
                    _ => "• ".to_string(),
                };
                self.pending_marker = Some(marker);
            }
            Tag::Strong | Tag::Emphasis | Tag::Strikethrough => {
                if matches!(tag, Tag::Strong) {
                    self.bold += 1;
                }
            }
            Tag::Link { .. } => self.link += 1,
            Tag::Image { .. } => {
                self.ensure_line();
                self.push(Segment::new("[image]", SegmentStyle::Dim));
                self.in_image = true;
            }
            Tag::TableCell => self.table_cell_open = true,
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd, commented_lines: &[String]) {
        match tag {
            TagEnd::Paragraph => {
                self.flush();
                // A second paragraph in the same list item lines up under
                // the item's text, not under its bullet.
                if !self.lists.is_empty() {
                    self.pending_marker = Some(self.continuation_indent());
                }
            }
            TagEnd::Heading(_) => {
                self.flush();
                self.heading = false;
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.quote_depth = self.quote_depth.saturating_sub(1);
            }
            TagEnd::CodeBlock => {
                if let Some((lang, buffer)) = self.code.take() {
                    self.code_block(&lang, &buffer, commented_lines);
                }
            }
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
                self.pending_marker = None;
            }
            TagEnd::Item => {
                self.flush();
                self.pending_marker = None;
            }
            TagEnd::Strong => self.bold = self.bold.saturating_sub(1),
            TagEnd::Link => self.link = self.link.saturating_sub(1),
            TagEnd::Image => self.in_image = false,
            TagEnd::TableCell => {
                self.ensure_line();
                self.push(Segment::new(" | ", SegmentStyle::Dim));
                self.table_cell_open = false;
            }
            TagEnd::TableHead | TagEnd::TableRow => self.flush(),
            _ => {}
        }
    }

    fn code_block(&mut self, lang: &str, buffer: &str, commented_lines: &[String]) {
        let code: Vec<&str> = buffer
            .strip_suffix('\n')
            .unwrap_or(buffer)
            .split('\n')
            .collect();
        let indent = self.list_indent();
        if lang == "suggestion" {
            for line in commented_lines {
                self.lines.push(CommentLine {
                    kind: LineKind::Suggestion,
                    segments: vec![Segment::new(
                        format!("{indent}- {line}"),
                        SegmentStyle::Removed,
                    )],
                });
            }
            for line in &code {
                self.lines.push(CommentLine {
                    kind: LineKind::Suggestion,
                    segments: vec![Segment::new(
                        format!("{indent}+ {line}"),
                        SegmentStyle::Added,
                    )],
                });
            }
            return;
        }
        for line in code.iter().take(MAX_CODE_BLOCK_LINES) {
            self.lines.push(CommentLine {
                kind: LineKind::Code,
                segments: vec![
                    Segment::new(indent.clone(), SegmentStyle::Plain),
                    Segment::new(format!("  {line}  "), SegmentStyle::Code),
                ],
            });
        }
        if code.len() > MAX_CODE_BLOCK_LINES {
            self.lines.push(CommentLine {
                kind: LineKind::Code,
                segments: vec![Segment::new(
                    format!(
                        "{indent}…+{}",
                        plural(code.len() - MAX_CODE_BLOCK_LINES, "line")
                    ),
                    SegmentStyle::Dim,
                )],
            });
        }
    }

    fn list_indent(&self) -> String {
        "  ".repeat(self.lists.len().saturating_sub(1))
    }

    fn continuation_indent(&self) -> String {
        if self.lists.is_empty() {
            String::new()
        } else {
            " ".repeat(self.lists.len() * 2)
        }
    }

    fn ensure_line(&mut self) {
        if self.current.is_some() {
            return;
        }
        let mut segments = Vec::new();
        if self.quote_depth > 0 {
            segments.push(Segment::new(
                "│ ".repeat(self.quote_depth),
                SegmentStyle::Dim,
            ));
        }
        if let Some(marker) = self.pending_marker.take() {
            segments.push(Segment::new(
                format!("{}{marker}", self.list_indent()),
                SegmentStyle::Plain,
            ));
        }
        let kind = if self.quote_depth > 0 {
            LineKind::Quote
        } else {
            LineKind::Text
        };
        self.current = Some(CommentLine { kind, segments });
    }

    fn style(&self) -> SegmentStyle {
        if self.quote_depth > 0 {
            SegmentStyle::Dim
        } else if self.bold > 0 || self.heading {
            SegmentStyle::Bold
        } else if self.link > 0 {
            SegmentStyle::Link
        } else {
            SegmentStyle::Plain
        }
    }

    /// Pushes `text` in the current style, with `@mentions` bolded.
    fn push_text(&mut self, text: &str) {
        self.ensure_line();
        let style = self.style();
        for (part, is_mention) in split_mentions(text) {
            let style = if is_mention && style == SegmentStyle::Plain {
                SegmentStyle::Bold
            } else {
                style
            };
            self.push(Segment::new(part, style));
        }
    }

    fn push(&mut self, segment: Segment) {
        if let Some(line) = &mut self.current {
            match line.segments.last_mut() {
                Some(last) if last.style == segment.style => last.text.push_str(&segment.text),
                _ => line.segments.push(segment),
            }
        }
    }

    fn flush(&mut self) {
        if let Some(line) = self.current.take() {
            self.lines.push(line);
        }
    }

    fn finish(mut self) -> Vec<CommentLine> {
        self.flush();
        self.lines
    }
}

/// Splits `text` around `@login` mentions, flagging which parts are one.
fn split_mentions(text: &str) -> Vec<(String, bool)> {
    let mut parts = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find('@') {
        let preceded_by_word = rest[..at]
            .chars()
            .last()
            .is_some_and(|c| c.is_alphanumeric());
        let login_len = rest[at + 1..]
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
            .unwrap_or(rest.len() - at - 1);
        if preceded_by_word || login_len == 0 {
            parts.push((rest[..=at].to_string(), false));
            rest = &rest[at + 1..];
            continue;
        }
        if at > 0 {
            parts.push((rest[..at].to_string(), false));
        }
        parts.push((rest[at..at + 1 + login_len].to_string(), true));
        rest = &rest[at + 1 + login_len..];
    }
    if !rest.is_empty() {
        parts.push((rest.to_string(), false));
    }
    // Merge the non-mention pieces the loop split at a lone `@`.
    let mut merged: Vec<(String, bool)> = Vec::new();
    for (part, is_mention) in parts {
        match merged.last_mut() {
            Some((last, false)) if !is_mention => last.push_str(&part),
            _ => merged.push((part, is_mention)),
        }
    }
    merged
}

fn strip_tags(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

/// A thread drawn for the diff pane (ADR 0100): folded to one line
/// (`▸ ❝ author  gist  …+N lines · R replies`), or open in full — each
/// comment's author, then its rendered body indented under it.
pub fn thread_lines(
    comments: &[(String, String)],
    commented_lines: &[String],
    open: bool,
) -> Vec<CommentLine> {
    const INDENT: &str = "    ";
    const BODY_INDENT: &str = "        ";
    let Some(((first_author, first_body), replies)) = comments.split_first() else {
        return Vec::new();
    };
    if !open {
        let (gist_segments, more_lines) = gist(first_body, commented_lines);
        let mut segments = vec![
            Segment::new(format!("{INDENT}▸ ❝ "), SegmentStyle::Mark),
            Segment::new(first_author.clone(), SegmentStyle::Bold),
            Segment::new("  ", SegmentStyle::Plain),
        ];
        segments.extend(gist_segments);
        let mut folded = Vec::new();
        if more_lines > 0 {
            folded.push(format!("…+{}", plural(more_lines, "line")));
        }
        if !replies.is_empty() {
            folded.push(if replies.len() == 1 {
                "1 reply".to_string()
            } else {
                format!("{} replies", replies.len())
            });
        }
        if !folded.is_empty() {
            segments.push(Segment::new(
                format!("  {}", folded.join(" · ")),
                SegmentStyle::Dim,
            ));
        }
        return vec![CommentLine {
            kind: LineKind::Text,
            segments,
        }];
    }
    let mut lines = vec![CommentLine {
        kind: LineKind::Text,
        segments: vec![
            Segment::new(format!("{INDENT}▾ ❝ "), SegmentStyle::Mark),
            Segment::new(first_author.clone(), SegmentStyle::Bold),
        ],
    }];
    lines.extend(
        render_body(first_body, commented_lines)
            .into_iter()
            .map(|line| line.indented(BODY_INDENT)),
    );
    for (author, body) in replies {
        lines.push(CommentLine {
            kind: LineKind::Text,
            segments: vec![
                Segment::new(format!("{INDENT}  └ "), SegmentStyle::Dim),
                Segment::new(author.clone(), SegmentStyle::Bold),
            ],
        });
        lines.extend(
            render_body(body, commented_lines)
                .into_iter()
                .map(|line| line.indented(BODY_INDENT)),
        );
    }
    lines
}

#[cfg(test)]
#[path = "comment_markdown_tests.rs"]
mod tests;
