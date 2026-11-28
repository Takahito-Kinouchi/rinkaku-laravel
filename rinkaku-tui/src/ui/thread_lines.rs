//! Draws a review thread's rendered lines (ADR 0100) for the Diff pane: the
//! styling `crate::comment_markdown` named, on a tinted ground that sets a
//! thread apart from the code it sits under.

use super::diff_pane::{ADDED_BG, REMOVED_BG};
use crate::comment_markdown::{CommentLine, SegmentStyle};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

/// The ground every thread line is drawn on.
pub(crate) const THREAD_BG: Color = Color::Indexed(236);
/// Inline code and code blocks inside a comment.
const CODE_BG: Color = Color::Indexed(238);

/// One thread line, led by the one-column gutter every diff body row has,
/// so the thread's text lines up with the code's.
pub(crate) fn thread_line(line: &CommentLine) -> Line<'static> {
    let mut spans = vec![Span::raw(" ")];
    spans.extend(
        line.segments
            .iter()
            .map(|segment| Span::styled(segment.text.clone(), segment_style(segment.style))),
    );
    Line::from(spans).style(Style::default().bg(THREAD_BG))
}

fn segment_style(style: SegmentStyle) -> Style {
    match style {
        SegmentStyle::Plain => Style::default(),
        SegmentStyle::Bold | SegmentStyle::Mark => Style::default().add_modifier(Modifier::BOLD),
        SegmentStyle::Code => Style::default().bg(CODE_BG),
        SegmentStyle::Dim => crate::glyph::deferred(),
        SegmentStyle::Link => Style::default().add_modifier(Modifier::UNDERLINED),
        SegmentStyle::Removed => Style::default().bg(REMOVED_BG),
        SegmentStyle::Added => Style::default().bg(ADDED_BG),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::comment_markdown::{LineKind, Segment};
    use pretty_assertions::assert_eq;

    #[test]
    fn should_draw_a_thread_line_on_the_thread_ground_behind_a_gutter_column() {
        let line = CommentLine {
            kind: LineKind::Text,
            segments: vec![
                Segment {
                    text: "alice".to_string(),
                    style: SegmentStyle::Bold,
                },
                Segment {
                    text: " uses ".to_string(),
                    style: SegmentStyle::Plain,
                },
                Segment {
                    text: "x".to_string(),
                    style: SegmentStyle::Code,
                },
            ],
        };

        let actual = thread_line(&line);

        assert_eq!(
            Line::from(vec![
                Span::raw(" "),
                Span::styled("alice", Style::default().add_modifier(Modifier::BOLD)),
                Span::raw(" uses "),
                Span::styled("x", Style::default().bg(CODE_BG)),
            ])
            .style(Style::default().bg(THREAD_BG)),
            actual
        );
    }
}
