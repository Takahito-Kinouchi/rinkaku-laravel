use super::*;
use crate::review_threads::{ReviewThread, ThreadComment, ThreadSide};
use pretty_assertions::assert_eq;

// ADR 0100: the symbol under the cursor has its review threads open; `z`
// folds them, and moving to another symbol brings the default back.

const DIFF: &str =
    "diff --git a/lib.rs b/lib.rs\n--- a/lib.rs\n+++ b/lib.rs\n@@ -0,0 +1,1 @@\n+fn foo() {}\n";

fn thread() -> ReviewThread {
    ReviewThread {
        path: "lib.rs".to_string(),
        line: Some(1),
        start_line: None,
        side: ThreadSide::Right,
        is_resolved: false,
        is_outdated: false,
        comments: vec![ThreadComment {
            author: "alice".to_string(),
            body: "first\n\nsecond".to_string(),
        }],
    }
}

/// How many rows the review thread takes in the Diff pane's content.
fn thread_rows(app: &App, report: &Report) -> usize {
    let hunks = crate::diff_view::parse_diff_hunks(DIFF);
    match app.diff_pane_content(report, &hunks) {
        crate::diff_shape::DiffPaneContent::File(hunks) => hunks
            .iter()
            .flat_map(|hunk| &hunk.threads)
            .map(|thread| thread.lines.len())
            .sum(),
        crate::diff_shape::DiffPaneContent::Empty => 0,
    }
}

#[test]
fn should_open_the_cursor_symbols_thread_and_fold_it_on_z() {
    let report = report_with_one_symbol();
    let app = App::new(&report)
        .with_review_threads(&report, vec![thread()])
        .handle_key(InputKey::Down);
    assert_eq!(Some("lib.rs::foo"), app.selected_symbol_id());

    let open = thread_rows(&app, &report);
    let folded = thread_rows(&app.clone().handle_key(InputKey::ToggleThreads), &report);
    let reopened = thread_rows(
        &app.handle_key(InputKey::ToggleThreads)
            .handle_key(InputKey::ToggleThreads),
        &report,
    );

    assert_eq!((3, 1, 3), (open, folded, reopened));
}

#[test]
fn should_fold_every_thread_while_the_cursor_is_on_the_file_row() {
    let report = report_with_one_symbol();
    let app = App::new(&report).with_review_threads(&report, vec![thread()]);

    assert_eq!(1, thread_rows(&app, &report));
}

#[test]
fn should_count_the_thread_read_once_its_symbol_is_checked() {
    let report = report_with_one_symbol();
    let app = App::new(&report)
        .with_review_threads(&report, vec![thread()])
        .handle_key(InputKey::Down);
    let before = app.review_threads().unread(|id| app.is_checked(id));

    let app = app.handle_key(InputKey::Select);

    assert_eq!(
        (1, 0),
        (before, app.review_threads().unread(|id| app.is_checked(id)))
    );
}
