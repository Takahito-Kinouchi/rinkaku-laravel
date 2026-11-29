use super::*;
use pretty_assertions::assert_eq;

fn text_of(lines: &[CommentLine]) -> Vec<String> {
    lines.iter().map(CommentLine::text).collect()
}

fn seg(text: &str, style: SegmentStyle) -> Segment {
    Segment::new(text, style)
}

#[test]
fn should_draw_list_items_with_bullets_and_numbers() {
    let actual = text_of(&render_body("- one\n- two\n\n1. first\n2. second\n", &[]));

    assert_eq!(vec!["• one", "• two", "1. first", "2. second"], actual);
}

#[test]
fn should_draw_task_list_items_as_boxes() {
    let actual = text_of(&render_body("- [ ] todo\n- [x] done\n", &[]));

    assert_eq!(vec!["[ ] todo", "[x] done"], actual);
}

#[test]
fn should_draw_a_heading_as_bold_text_without_the_hashes() {
    let actual = render_body("### Check this", &[]);

    assert_eq!(
        vec![CommentLine {
            kind: LineKind::Text,
            segments: vec![seg("Check this", SegmentStyle::Bold)],
        }],
        actual
    );
}

#[test]
fn should_style_inline_code_bold_links_and_mentions() {
    let actual = render_body(
        "see `kind_abbrev` and **this**, [ADR](https://x) @alice",
        &[],
    );

    assert_eq!(
        vec![CommentLine {
            kind: LineKind::Text,
            segments: vec![
                seg("see ", SegmentStyle::Plain),
                seg("kind_abbrev", SegmentStyle::Code),
                seg(" and ", SegmentStyle::Plain),
                seg("this", SegmentStyle::Bold),
                seg(", ", SegmentStyle::Plain),
                seg("ADR", SegmentStyle::Link),
                seg(" ", SegmentStyle::Plain),
                seg("@alice", SegmentStyle::Bold),
            ],
        }],
        actual
    );
}

#[test]
fn should_dim_a_quote_behind_a_bar() {
    let actual = render_body("> said before", &[]);

    assert_eq!(
        vec![CommentLine {
            kind: LineKind::Quote,
            segments: vec![seg("│ said before", SegmentStyle::Dim)],
        }],
        actual
    );
}

#[test]
fn should_draw_a_suggestion_as_a_diff_against_the_commented_lines() {
    let actual = render_body(
        "```suggestion\nlet b = 2;\n```",
        &["let a = 1;".to_string()],
    );

    assert_eq!(
        vec![
            CommentLine {
                kind: LineKind::Suggestion,
                segments: vec![seg("- let a = 1;", SegmentStyle::Removed)],
            },
            CommentLine {
                kind: LineKind::Suggestion,
                segments: vec![seg("+ let b = 2;", SegmentStyle::Added)],
            },
        ],
        actual
    );
}

#[test]
fn should_fold_a_long_code_block_after_the_line_limit() {
    let body = format!("```rust\n{}```", "x\n".repeat(MAX_CODE_BLOCK_LINES + 3));

    let actual = text_of(&render_body(&body, &[]));

    assert_eq!(
        (MAX_CODE_BLOCK_LINES + 1, Some("…+3 lines".to_string())),
        (actual.len(), actual.last().cloned())
    );
}

#[test]
fn should_replace_an_image_and_drop_html_tags() {
    let actual = text_of(&render_body("![shot](a.png) <b>bold</b> text", &[]));

    assert_eq!(vec!["[image] bold text"], actual);
}

#[test]
fn should_gist_a_quoted_reply_by_its_own_first_line() {
    let (segments, more) = gist("> earlier point\n\nI agree, done.", &[]);

    assert_eq!(
        (vec![seg("I agree, done.", SegmentStyle::Plain)], 1),
        (segments, more)
    );
}

#[test]
fn should_gist_a_suggestion_only_body_by_a_label() {
    let (segments, more) = gist("```suggestion\nnew\n```", &["old".to_string()]);

    assert_eq!(
        (vec![seg("[suggestion] 2 lines", SegmentStyle::Dim)], 0),
        (segments, more)
    );
}

#[test]
fn should_fold_a_thread_to_one_line_with_what_it_hides() {
    let comments = vec![
        (
            "alice".to_string(),
            "- first\n- second\n- third".to_string(),
        ),
        ("bob".to_string(), "ok".to_string()),
    ];

    let actual = thread_lines(&comments, &[], false);

    assert_eq!(
        vec!["    ▸ ❝ alice  • first  …+2 lines · 1 reply".to_string()],
        text_of(&actual)
    );
}

#[test]
fn should_open_a_thread_with_each_comment_under_its_author() {
    let comments = vec![
        ("alice".to_string(), "Fix this?".to_string()),
        ("bob".to_string(), "Done.".to_string()),
    ];

    let actual = thread_lines(&comments, &[], true);

    assert_eq!(
        vec![
            "    ▾ ❝ alice",
            "        Fix this?",
            "      └ bob",
            "        Done.",
        ],
        text_of(&actual)
    );
}
