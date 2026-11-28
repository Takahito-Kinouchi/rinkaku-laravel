use super::*;
use crate::comment_markdown::CommentLine;
use crate::review_threads::{ReviewThread, ThreadComment};
use pretty_assertions::assert_eq;

// ADR 0100: a review thread is placed under the line it is attached to,
// open when that line is in the open range, folded otherwise, and its rows
// are part of the coordinate model every row-measuring feature reads.

/// One hunk: `keep` (old 10 / new 10), `- gone` (old 11), `+ added` (new
/// 11), `tail` (old 12 / new 12).
fn content() -> DiffPaneContent {
    DiffPaneContent::File(vec![attributed(
        0,
        Hunk {
            header: "@@ -10,3 +10,3 @@".to_string(),
            new_range: Some((10, 12)),
            lines: vec![
                line(DiffLineKind::Context, "keep"),
                line(DiffLineKind::Removed, "gone"),
                line(DiffLineKind::Added, "added"),
                line(DiffLineKind::Context, "tail"),
            ],
        },
    )])
}

fn line(kind: DiffLineKind, content: &str) -> crate::diff_view::DiffLine {
    crate::diff_view::DiffLine {
        kind,
        content: content.to_string(),
    }
}

fn thread(side: ThreadSide, line: usize, body: &str) -> ReviewThread {
    ReviewThread {
        path: "lib.rs".to_string(),
        line: Some(line),
        start_line: None,
        side,
        is_resolved: false,
        is_outdated: false,
        comments: vec![ThreadComment {
            author: "alice".to_string(),
            body: body.to_string(),
        }],
    }
}

fn index(threads: Vec<ReviewThread>) -> ThreadIndex {
    ThreadIndex::new(&empty_report(), threads)
}

fn placed(content: &DiffPaneContent) -> Vec<(usize, ThreadSide, usize)> {
    match content {
        DiffPaneContent::File(hunks) => hunks[0]
            .threads
            .iter()
            .map(|thread| (thread.after_line, thread.side, thread.lines.len()))
            .collect(),
        DiffPaneContent::Empty => vec![],
    }
}

#[test]
fn should_place_a_thread_under_its_line_on_either_side() {
    let threads = index(vec![
        thread(ThreadSide::Right, 11, "on the added line"),
        thread(ThreadSide::Left, 11, "on the removed line"),
    ]);

    let actual = attach_review_threads(content(), &threads, "lib.rs", None);

    assert_eq!(
        vec![(2, ThreadSide::Right, 1), (1, ThreadSide::Left, 1)],
        placed(&actual)
    );
}

#[test]
fn should_open_a_thread_whose_line_is_in_the_open_range() {
    let threads = index(vec![thread(ThreadSide::Right, 11, "one\n\ntwo")]);

    let actual = attach_review_threads(
        content(),
        &threads,
        "lib.rs",
        Some(LineRange { start: 10, end: 12 }),
    );

    // The author line, then the two paragraphs.
    assert_eq!(vec![(2, ThreadSide::Right, 3)], placed(&actual));
}

#[test]
fn should_leave_out_a_thread_on_a_line_no_hunk_shows() {
    let threads = index(vec![thread(ThreadSide::Right, 40, "far away")]);

    let actual = attach_review_threads(content(), &threads, "lib.rs", None);

    assert_eq!(Vec::<(usize, ThreadSide, usize)>::new(), placed(&actual));
}

#[test]
fn should_diff_a_suggestion_against_the_line_it_is_attached_to() {
    let threads = index(vec![thread(
        ThreadSide::Right,
        11,
        "```suggestion\nbetter\n```",
    )]);

    let actual = attach_review_threads(
        content(),
        &threads,
        "lib.rs",
        Some(LineRange { start: 11, end: 11 }),
    );

    let DiffPaneContent::File(hunks) = actual else {
        panic!("expected file content");
    };
    let texts: Vec<String> = hunks[0].threads[0]
        .lines
        .iter()
        .map(|line: &CommentLine| line.segments.iter().map(|s| s.text.as_str()).collect())
        .collect();
    assert_eq!(
        vec!["    ▾ ❝ alice", "        - added", "        + better"],
        texts
    );
}

#[test]
fn should_count_thread_rows_in_the_row_model_in_both_view_modes() {
    let threads = index(vec![thread(ThreadSide::Right, 11, "a\n\nb")]);
    let content = attach_review_threads(
        content(),
        &threads,
        "lib.rs",
        Some(LineRange { start: 10, end: 12 }),
    );

    // Header + 4 body rows + 3 thread rows; split pairs `gone`/`added`
    // onto one row and adds a filler, keeping 4 body rows.
    let unified = read_through_claim(
        &content,
        &[],
        ReadThroughSelection::FileRow,
        DiffViewMode::Unified,
    );
    let split = read_through_claim(
        &content,
        &[],
        ReadThroughSelection::FileRow,
        DiffViewMode::Split,
    );

    assert_eq!((8, 8), (unified.len(), split.len()));
}
