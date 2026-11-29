use super::*;
use pretty_assertions::assert_eq;
use rinkaku_core::diff::LineRange;
use rinkaku_core::extract::{ExtractedSymbol, SymbolKind};
use rinkaku_core::graph::SymbolGraph;
use rinkaku_core::render::{FileReport, ReportOrigin};

fn symbol(id: &str, start: usize, end: usize) -> ExtractedSymbol {
    ExtractedSymbol {
        id: id.to_string(),
        name: id.to_string(),
        kind: SymbolKind::Function,
        signature: String::new(),
        range: LineRange { start, end },
        container: None,
        referenced_names: vec![],
        referenced_method_names: vec![],
        dependencies: vec![],
        omitted_dependency_matches: 0,
        is_test: false,
        classification: None,
        previous_signature: None,
    }
}

/// `lib.rs`: `outer` 1-30 holding `inner` 10-20, then `later` 40-50.
fn report() -> Report {
    Report {
        origin: ReportOrigin::Diff,
        files: vec![FileReport {
            path: "lib.rs".to_string(),
            symbols: vec![
                symbol("outer", 1, 30),
                symbol("inner", 10, 20),
                symbol("later", 40, 50),
            ],
        }],
        skipped: vec![],
        graph: SymbolGraph {
            nodes: vec![],
            edges: vec![],
            roots: vec![],
        },
        tests: vec![],
        fan_ins: vec![],
        test_coverage: vec![],
        file_size_warnings: vec![],
        file_size_bands: vec![],
        removed: vec![],
        non_symbol_changes: vec![],
    }
}

fn thread(line: usize) -> ReviewThread {
    ReviewThread {
        path: "lib.rs".to_string(),
        line: Some(line),
        start_line: None,
        side: ThreadSide::Right,
        is_resolved: false,
        is_outdated: false,
        comments: vec![ThreadComment {
            author: "alice".to_string(),
            body: "hm".to_string(),
        }],
    }
}

#[test]
fn should_attribute_a_thread_to_the_innermost_symbol_holding_its_line() {
    let index = ThreadIndex::new(&report(), vec![thread(15), thread(25)]);

    assert_eq!(
        (1, 1, 0),
        (
            index.count_for_symbol("inner"),
            index.count_for_symbol("outer"),
            index.count_for_symbol("later")
        )
    );
}

#[test]
fn should_attribute_a_thread_between_symbols_to_the_nearest_one_above() {
    let index = ThreadIndex::new(&report(), vec![thread(35)]);

    assert_eq!(1, index.count_for_symbol("outer"));
}

#[test]
fn should_count_resolved_threads_without_showing_them_and_drop_outdated_ones() {
    let resolved = ReviewThread {
        is_resolved: true,
        ..thread(15)
    };
    let outdated = ReviewThread {
        is_outdated: true,
        line: None,
        ..thread(15)
    };

    let index = ThreadIndex::new(&report(), vec![resolved, outdated, thread(45)]);

    assert_eq!(
        (1, 1, 0),
        (
            index.resolved(),
            index.on_path("lib.rs").count(),
            index.count_for_symbol("inner")
        )
    );
}

#[test]
fn should_count_a_thread_as_read_once_its_symbol_is_checked() {
    let index = ThreadIndex::new(&report(), vec![thread(15), thread(45)]);

    assert_eq!(1, index.unread(|id| id == "inner"));
}
