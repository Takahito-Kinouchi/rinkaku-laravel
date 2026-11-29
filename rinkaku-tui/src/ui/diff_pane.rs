//! Diff right-pane (TUI iteration 2, [`crate::app::RightPane::Diff`]; ADR
//! 0072 reshapes its content): the selected file's raw `git diff` hunks, in
//! original order, unchanged regardless of whether a file row or a symbol
//! row within it is selected — a symbol selection only changes where the
//! pane auto-scrolls to.

use super::RightPaneRender;
use super::scroll::{
    Body, ReadThroughRows, render_marked_scrollable_pane, truncate_line_to_width,
    truncate_to_width_keeping_tail,
};
use super::style::{expand_tabs_text, pane_border_style, styled_content_spans};
use crate::app::{App, DiffTarget, DiffViewMode, Focus, ReadThrough};
use crate::diff_shape::{self, AttributedHunk, DiffPaneContent, ReadThroughSelection};
use crate::diff_view::{DiffLine, DiffLineKind};
use crate::highlight::{self, HighlightedFile, TokenSpan};
use crate::row_view::symbol_marker_span;
use crate::tree::NodeKind;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};
use rinkaku_core::diff::LineRange;
use rinkaku_core::render::Report;

/// The Diff pane's own area width below which split (side-by-side)
/// rendering falls back to unified regardless of [`DiffViewMode`] (ADR 0044
/// decision 7): 100 columns leaves roughly 49 usable columns per side after
/// the border and the 1-column gutter — narrower than that, a real code
/// line wraps onto several visual rows on each side and the two columns no
/// longer stay visually aligned, defeating split view's own purpose.
pub(crate) const MIN_SPLIT_VIEW_WIDTH: u16 = 100;

/// Background tint for an `Added`/`Removed` line (ADR 0018 decision: diff
/// signal moves to the background so a token's own color can carry the
/// foreground). 256-color indexed dark green/red rather than the named
/// `Color::Green`/`Color::Red` used for the `+`/`-` marker itself — a
/// named-color *background* at full saturation would fight with the
/// foreground token colors for attention, whereas these dim indexed tones
/// (in the xterm 256 palette's grayscale-adjacent dark green/red range)
/// stay legible as "this line changed" without competing with the text.
pub(crate) const ADDED_BG: Color = Color::Indexed(22);
pub(crate) const REMOVED_BG: Color = Color::Indexed(52);

/// The Diff pane's base title (before [`super::scroll::scroll_indicator`]'s
/// suffix is appended) — always the plain `" Diff "` every other pane's
/// title uses. Naming the current row now lives in
/// [`diff_pane_header_lines`] instead (a 2-line in-pane header, not the
/// title), since a symbol/file name plus its full path routinely overflows
/// the width the title bar had to work with.
pub(crate) const DIFF_PANE_TITLE: &str = " Diff ";

/// Builds the Diff pane's pinned in-pane header (above the scrollable hunk
/// content via `render_scrollable_pane`'s `header_lines` parameter, so it
/// stays visible however far the reviewer scrolls into the hunks). ADR 0099
/// decision 5: the header says only what the diff below cannot.
///
/// - Line 1 (bold): the row's own tree mark (`mark`, for a symbol row),
///   then `"<symbol name> · <path>"` for a symbol row, or the bare `path`
///   for a file row (`selection_name` is `None` there). Truncated from the
///   *head* when it overflows `width` — the symbol name or a path's
///   basename is the informative tail.
/// - Line 2 (only when `used_by` is non-empty): `↑ N: a · b ×2 · ...`, the
///   production symbols that use this one — the same set behind the tree
///   row's flush-right count (`crate::row_view::row_uses_count`) — with
///   `(M unchecked)` after `N` once some of them are checked off.
///
/// The `range: 23-73, ...` line this header used to carry is gone: it
/// listed the whole file's hunks, so it read the same for every symbol in
/// the file.
pub(crate) fn diff_pane_header_lines(
    mark: Option<Span<'static>>,
    selection_name: Option<&str>,
    path: &str,
    used_by: &[String],
    unchecked_users: usize,
    width: usize,
) -> Vec<Line<'static>> {
    let identification = match selection_name {
        Some(name) => format!("{name} · {path}"),
        None => path.to_string(),
    };
    let mut first_line = Vec::new();
    let mut name_budget = width;
    if let Some(mark) = mark.filter(|mark| !mark.content.trim().is_empty()) {
        name_budget = name_budget.saturating_sub(mark.width() + 1);
        first_line.push(mark);
        first_line.push(Span::raw(" "));
    }
    first_line.push(Span::styled(
        truncate_to_width_keeping_tail(&identification, name_budget),
        Style::default().add_modifier(Modifier::BOLD),
    ));
    let mut lines = vec![Line::from(first_line)];

    if !used_by.is_empty() {
        // How many are left to read only once the reviewer has started
        // checking them off (ADR 0099 decision 5): before that it would
        // just repeat the total.
        let progress = if unchecked_users == used_by.len() {
            String::new()
        } else {
            format!(" ({unchecked_users} unchecked)")
        };
        let users = Line::from(vec![
            Span::styled(
                format!("{} {}{progress}: ", crate::glyph::USED_BY, used_by.len()),
                crate::glyph::selection(),
            ),
            Span::raw(users_summary(used_by)),
        ]);
        lines.push(truncate_line_to_width(&users, width));
    }

    lines
}

/// `used_by`'s names joined with ` · `, a name that appears several times
/// (two `kind_abbrev`s in different files) written once as `name ×N`.
/// `used_by` arrives sorted (`rinkaku_core::graph::FanIn::used_by`), so
/// equal names are adjacent.
pub(crate) fn users_summary(used_by: &[String]) -> String {
    let mut parts: Vec<String> = Vec::new();
    for group in used_by.chunk_by(|a, b| a == b) {
        match group.len() {
            1 => parts.push(group[0].clone()),
            count => parts.push(format!("{} ×{count}", group[0])),
        }
    }
    parts.join(" · ")
}

/// Draws the diff pane (TUI iteration 2, [`crate::app::RightPane::Diff`];
/// ADR 0072 reshapes its content): the selected file's raw hunks, in
/// original order — `diff_content` is already shaped by
/// `crate::diff_shape::build_diff_pane_content`, computed once per handled
/// key by `crate::run_app` (this function must not call it itself, mirroring
/// `App::selected_blast_radius_view`'s own "must not call from `ui::draw`"
/// constraint and the reason it exists — see that method's doc comment).
/// A directory row, or a row with nothing to show (no hunks found, e.g. a
/// mismatch between `report` and the diff), falls back to a placeholder
/// message rather than an empty pane; `App::selected_diff_target` is called
/// here (not cached) purely to pick which of the two placeholder messages
/// applies — it is an O(rows) lookup, not the O(diff size) hunk-walk
/// `diff_content` itself avoids recomputing.
///
/// Returns the clamped scroll offset actually applied — `None` when the
/// placeholder path was taken, mirroring `draw_detail_pane`'s own return
/// value for the identical reason (`render_scrollable_pane`'s doc comment)
/// — together with ADR 0088's [`ReadThrough`] report for the selected
/// symbol, likewise `None` on the placeholder path (nothing rendered means
/// nothing measured, and `crate::run_app` must not read a stale count as
/// if it described the frame just drawn).
pub(crate) fn draw_diff_pane(
    frame: &mut Frame,
    app: &App,
    report: &Report,
    diff_content: &crate::diff_shape::DiffPaneContent,
    diff_highlights: &[HighlightedFile],
    annotation_markers: &crate::annotation_markers::AnnotationMarkers,
    area: Rect,
) -> RightPaneRender {
    use crate::diff_shape::DiffPaneContent;

    let focused = app.focus() == Focus::Right;
    let target = app.selected_diff_target(report);
    let path: &str = match &target {
        Some(DiffTarget::File { path }) => path.as_str(),
        None => "",
    };

    let hunks: &[AttributedHunk] = match diff_content {
        DiffPaneContent::Empty => {
            let message = match &target {
                None => "(select a symbol or file row to see its diff)".to_string(),
                Some(_) => format!("(no diff hunks found for {path})"),
            };
            let block = Block::bordered()
                .title(DIFF_PANE_TITLE)
                .border_style(pane_border_style(focused));
            let paragraph = Paragraph::new(message)
                .block(block)
                .wrap(ratatui::widgets::Wrap { trim: false });
            frame.render_widget(paragraph, area);
            return RightPaneRender::default();
        }
        DiffPaneContent::File(hunks) => hunks,
    };

    let highlighted_file = highlight::highlighted_file(diff_highlights, path);

    // ADR 0044 decision 7: split view falls back to unified below
    // `MIN_SPLIT_VIEW_WIDTH`, regardless of `diff_view_mode` — a pane this
    // narrow cannot show two aligned columns without each one wrapping to a
    // different visual-row count, defeating the alignment split view exists
    // for. The toggle itself is untouched (`app.diff_view_mode()` keeps its
    // real value), so widening the terminal immediately shows split without
    // needing `v` pressed again.
    let split_requested = app.diff_view_mode() == DiffViewMode::Split;
    let split_fits = area.width >= MIN_SPLIT_VIEW_WIDTH;
    let render_split = split_requested && split_fits;

    let mut unified_lines = if render_split {
        Vec::new()
    } else {
        diff_pane_lines(hunks, highlighted_file, annotation_markers, path)
    };
    let mut split_rows = if render_split {
        diff_pane_split_rows(hunks, highlighted_file, annotation_markers, path)
    } else {
        (Vec::new(), Vec::new())
    };

    let view_mode = if render_split {
        DiffViewMode::Split
    } else {
        DiffViewMode::Unified
    };
    let marked_rows = range_bar_lines(app, report, diff_content, view_mode);
    if render_split {
        mark_range_bar_lines(&mut split_rows.1, &marked_rows);
    } else {
        mark_range_bar_lines(&mut unified_lines, &marked_rows);
    }
    let selection_is_symbol = selected_row_is_symbol(app);
    let claimed_rows = claimed_read_through_rows(
        app,
        report,
        diff_content,
        path,
        selection_is_symbol,
        view_mode,
    );

    let header_width = area.width.saturating_sub(2) as usize;

    // `selected_diff_header_name` returns the path itself on a file row
    // (its own doc comment), so it cannot be passed to
    // `diff_pane_header_lines` unconditionally — pairing it with `path`
    // there would print the path twice.
    let header_name = app.selected_diff_header_name();
    let selection_name = if selection_is_symbol {
        header_name
    } else {
        None
    };
    let user_ids = app
        .selected_symbol_id()
        .map(|id| app.edges().users_of(id))
        .unwrap_or(&[]);
    let unchecked_users = user_ids.iter().filter(|id| !app.is_checked(id)).count();
    let mut users: Vec<String> = user_ids
        .iter()
        .map(|id| app.edges().name_of(id).to_string())
        .collect();
    users.sort();
    let mut header_lines = diff_pane_header_lines(
        selected_row_mark(app),
        selection_name,
        path,
        &users,
        unchecked_users,
        header_width,
    );
    // ADR 0044 decision 7: the toggle stays flipped even when the pane is
    // too narrow to honor it — this note is the only visible sign why `v`
    // didn't change anything, rather than a silent no-op.
    if split_requested && !split_fits {
        header_lines.push(Line::styled(
            "(split view needs a wider pane)",
            Style::default().add_modifier(Modifier::DIM),
        ));
    }

    let body = if render_split {
        Body::Split(&split_rows.0, &split_rows.1)
    } else {
        Body::Single(&unified_lines)
    };

    let render = render_marked_scrollable_pane(
        frame,
        DIFF_PANE_TITLE,
        &header_lines,
        body,
        app.right_pane_scroll(),
        area,
        focused,
        read_through_rows(&claimed_rows, selection_is_symbol, app.focus()),
    );
    RightPaneRender {
        clamped_scroll: Some(render.clamped_scroll),
        read_through: Some(ReadThrough {
            rows_above: render.outside.above,
            rows_below: render.outside.below,
            // One row of overlap between consecutive screens (`less`'s own
            // convention): stepping by the full visible span would drop the
            // bottom row, which is routinely only *partly* visible — the
            // one row a reviewer has read least of.
            step: render.visible_logical_span.saturating_sub(1).max(1),
        }),
    }
}

/// The logical-line offsets (the same unit [`crate::diff_shape::marked_body_rows`]
/// returns and `Body::Single`/`Body::Split`'s slices are indexed by) the
/// range bar should paint, or an empty `Vec` when the selection has nothing
/// to mark — a file/directory row carries no [`crate::app::DiffFocus`]
/// (`App::selected_diff_focus` itself returns `None` there), which mirrors
/// [`crate::event_loop::scroll_sync::auto_scroll_for_diff_focus`]'s own
/// "nothing to auto-scroll to" case: that function leaves the pane's scroll
/// position untouched rather than jumping to line 0, so a file-row selection
/// draws no bar here either, keeping the two in the same "no principled
/// target" state instead of inventing one only the bar would show.
///
/// Cheap by construction: [`crate::diff_shape::marked_body_rows`] walks
/// `diff_content`, which is already scoped to the one selected file
/// (`DiffPaneContent`'s own doc comment) and already walked once per frame
/// by [`diff_pane_lines`]/[`diff_pane_split_rows`] — this adds no new
/// O(diff-size) work beyond what `draw_diff_pane` already does
/// unconditionally.
fn range_bar_lines(
    app: &App,
    report: &Report,
    diff_content: &DiffPaneContent,
    view_mode: DiffViewMode,
) -> Vec<usize> {
    let Some(range) = selected_symbol_range(app, report) else {
        return Vec::new();
    };
    diff_shape::marked_body_rows(diff_content, range, view_mode)
}

/// The selected symbol's own line range, or `None` on any row that carries
/// no [`crate::app::DiffFocus`] (a file or directory row, a removed symbol)
/// or whose focus names a symbol this `report` no longer holds.
fn selected_symbol_range(app: &App, report: &Report) -> Option<LineRange> {
    let focus = app.selected_diff_focus(report)?;
    report
        .files
        .iter()
        .find(|file| file.path == focus.path)
        .and_then(|file| file.symbols.iter().find(|s| s.id == focus.symbol_id))
        .map(|symbol| symbol.range)
}

/// The rows the current selection is responsible for reading through
/// ([`crate::diff_shape::read_through_claim`], ADR 0088's 2026-09-15
/// amendment) — a *file* row's claim is the body above its first symbol
/// (the whole body when the file yields no symbols at all), a symbol row's
/// is its own change plus whatever follows it up to the next symbol.
///
/// The file's symbol ranges come from its [`Report`] entry; a path with no
/// entry at all (a skipped file — an unsupported language, a binary blob)
/// contributes no ranges, which is what makes its file row claim the whole
/// diff rather than nothing.
///
/// Empty for a row that reaches this pane with no diff of its own, which
/// [`read_through_rows`] turns into "walk past me".
fn claimed_read_through_rows(
    app: &App,
    report: &Report,
    diff_content: &DiffPaneContent,
    path: &str,
    selection_is_symbol: bool,
    view_mode: DiffViewMode,
) -> Vec<usize> {
    let symbol_ranges: Vec<_> = report
        .files
        .iter()
        .find(|file| file.path == path)
        .map(|file| file.symbols.iter().map(|symbol| symbol.range).collect())
        .unwrap_or_default();

    let selection = if selection_is_symbol {
        match selected_symbol_range(app, report) {
            Some(range) => ReadThroughSelection::Symbol(range),
            None => return Vec::new(),
        }
    } else {
        ReadThroughSelection::FileRow
    };

    diff_shape::read_through_claim(diff_content, &symbol_ranges, selection, view_mode)
}

/// What this frame offers to read through (ADR 0088 and its amendments),
/// given the selection's own claim and which pane holds the keys.
///
/// From the tree, the claim *is* the reading unit: each row pages the part
/// of the diff no other row will, so a top-to-bottom walk covers the whole
/// body and covers no row twice (ADR 0088's 2026-09-15 amendment). An
/// empty claim — a file row whose first symbol already starts at the first
/// rendered row — leaves nothing to page, so the keys move the cursor
/// instead.
///
/// [`Focus::Right`] on a file row keeps the whole diff as one reading
/// unit: the pane has the keys, no tree walk is running, and `ctrl-f`
/// there remains the deliberate way to skim a file top to bottom rather
/// than stopping where the first symbol begins.
fn read_through_rows(
    claimed_rows: &[usize],
    selection_is_symbol: bool,
    focus: Focus,
) -> ReadThroughRows<'_> {
    if focus == Focus::Right && !selection_is_symbol {
        ReadThroughRows::WholeBody
    } else if claimed_rows.is_empty() {
        ReadThroughRows::DeferredToRowWalk
    } else {
        ReadThroughRows::Claim(claimed_rows)
    }
}

/// Whether the row currently under the cursor is a present (non-removed)
/// symbol row — the same row-kind branch [`App::selected_diff_header_name`]
/// uses to decide whether its returned name is a symbol name (pair with
/// `path`) or a file path (already the whole identification, render bare).
fn selected_row_is_symbol(app: &App) -> bool {
    let rows = app.nav().rows(app.tree());
    let Some(row) = rows.get(app.nav().cursor()) else {
        return false;
    };
    matches!(&row.node.kind, NodeKind::Symbol(symbol_ref) if !symbol_ref.removed)
}

/// The tree mark of the row under the cursor ([`symbol_marker_span`]),
/// repeated in the header so the two panes agree on what the row is.
/// `None` on any non-symbol row.
fn selected_row_mark(app: &App) -> Option<Span<'static>> {
    let rows = app.nav().rows(app.tree());
    let row = rows.get(app.nav().cursor())?;
    match &row.node.kind {
        NodeKind::Symbol(symbol_ref) => Some(symbol_marker_span(symbol_ref, &row.node.badges)),
        _ => None,
    }
}

/// Formats `hunks` into styled lines (ADR 0072: original `git diff` order,
/// no per-symbol section headers): hunk headers stay dim, `+`/`-` marker
/// glyphs keep their existing bold green/red foreground, and each line's
/// own code tokens are colored by [`highlight::lookup_hunk_highlight_by_index`]
/// when available (ADR 0018) — falling back to [`plain_diff_line`]
/// (green/red foreground plus the same `ADDED_BG`/`REMOVED_BG` tint,
/// unstyled for context) when a hunk has no highlight (unknown extension,
/// parse/query failure, or `highlighted_file` itself being `None`) so
/// highlighting can never make a diff harder to read than before.
pub(crate) fn diff_pane_lines(
    hunks: &[AttributedHunk],
    highlighted_file: Option<&HighlightedFile>,
    annotation_markers: &crate::annotation_markers::AnnotationMarkers,
    path: &str,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for (hunk_index, attributed) in hunks.iter().enumerate() {
        if hunk_index > 0 {
            lines.push(Line::raw(""));
        }
        lines.push(Line::styled(
            attributed.hunk.header.clone(),
            Style::default().fg(Color::DarkGray),
        ));

        let hunk_highlight =
            highlight::lookup_hunk_highlight_by_index(highlighted_file, attributed.source_index);
        let new_side_lines = new_side_line_numbers(&attributed.hunk);

        for (line_index, line) in attributed.hunk.lines.iter().enumerate() {
            // `hunk_highlight` is `Option<&[LineHighlight]>`, and
            // `LineHighlight` is itself `Option<Vec<TokenSpan>>`
            // (per-line fallback within an otherwise-highlighted hunk) —
            // `flatten` collapses "no highlight data at all for this
            // hunk" and "this specific line had no highlight" into the
            // same `None` `diff_line` already treats as its fallback
            // signal.
            let token_spans = hunk_highlight
                .and_then(|lines| lines.get(line_index).cloned())
                .flatten();
            let has_annotation = new_side_lines[line_index].is_some_and(|line_no| {
                crate::annotation_markers::line_has_annotation(annotation_markers, path, line_no)
            });
            lines.push(prefix_annotation_marker(
                diff_line(line, token_spans),
                has_annotation,
            ));
            for thread in attributed.threads_after_line(line_index) {
                lines.extend(thread.lines.iter().map(super::thread_lines::thread_line));
            }
        }
    }
    lines
}

/// This hunk's own new-side line number for each of `hunk.lines`, `None`
/// for a `Removed` line — the anchor [`crate::annotation_markers`] needs to
/// decide whether a rendered row carries an annotation marker, which only a
/// line that actually exists in the new file can.
///
/// Narrows [`crate::diff_view::new_side_positions`], which gives *every*
/// row a coordinate (a `Removed` row gets the line it precedes, so
/// `crate::diff_shape`'s scroll sync can resolve it) — an annotation must
/// not be attributed to a line that was deleted, so the removed rows are
/// dropped back to `None` here rather than the walk being duplicated.
fn new_side_line_numbers(hunk: &crate::diff_view::Hunk) -> Vec<Option<usize>> {
    crate::diff_view::new_side_positions(hunk)
        .into_iter()
        .zip(&hunk.lines)
        .map(|(position, line)| match line.kind {
            DiffLineKind::Removed => None,
            DiffLineKind::Added | DiffLineKind::Context => position,
        })
        .collect()
}

/// Prepends a 1-character annotation-marker column (ADR 0048) to `line`: a
/// `✎` (ADR 0099, the same mark as the tree's `✎N` badge) when
/// `has_annotation`, a space otherwise — every diff-pane row
/// gets this column regardless, so the marker's presence/absence never
/// shifts the rest of the line's own columns out of alignment with its
/// neighbors.
fn prefix_annotation_marker(line: Line<'static>, has_annotation: bool) -> Line<'static> {
    let marker = if has_annotation {
        Span::styled(crate::glyph::NOTE, crate::glyph::uncolored_mark())
    } else {
        Span::raw(" ")
    };
    let mut spans = vec![marker];
    spans.extend(line.spans);
    // `Line::from(spans)` alone would drop `line.style` — the base style
    // `Line::styled` (e.g. `plain_diff_line`'s single-span Added/Removed
    // lines) applies at the *line* level, patched onto each span at render
    // time (`Line::styled_graphemes`), not copied onto the spans
    // themselves — so this rebuilt `Line` must carry the same base style
    // forward, or every span here silently loses its foreground/background.
    Line::from(spans).style(line.style)
}

/// The range bar's own span: a bold cyan `┃` (cyan = the current selection,
/// ADR 0099), painted into the gutter
/// column [`prefix_annotation_marker`] already reserves on every hunk body
/// row (ADR 0048) — the range bar never touches a hunk header or separator
/// row, both of which carry no such column ([`crate::diff_shape::marked_body_rows`]'s
/// own doc comment on why it excludes them).
fn range_bar_span() -> Span<'static> {
    Span::styled(
        crate::glyph::RANGE_BAR,
        crate::glyph::selection().add_modifier(Modifier::BOLD),
    )
}

/// Paints the range bar (bold yellow `┃`) into `lines[row]`'s gutter column
/// for every `row` in `marked_rows`, so the selected symbol's whole line
/// range reads as one continuous bar rather than a single target line —
/// this feature's whole point: auto-scroll alone gives no feedback once the
/// whole diff already fits on screen and no scroll ever happens.
///
/// The annotation marker (ADR 0048's `✎`, ADR 0099) wins on a row that carries
/// both: an annotation is a reviewer's own persistent note, so it stays
/// visible even where the range bar would otherwise paint over it — the
/// reverse priority of the two glyphs' shared gutter column.
///
/// Indices past `lines`' end are skipped rather than treated as an error —
/// `marked_rows`' own callers only ever pass offsets
/// [`crate::diff_shape::marked_body_rows`] resolved against this exact same
/// content, so this only guards against a defensive mismatch, not an
/// expected case.
fn mark_range_bar_lines(lines: &mut [Line<'static>], marked_rows: &[usize]) {
    for &row in marked_rows {
        let Some(line) = lines.get_mut(row) else {
            continue;
        };
        let Some(gutter) = line.spans.first_mut() else {
            continue;
        };
        if gutter.content.as_ref() == crate::glyph::NOTE {
            continue;
        }
        *gutter = range_bar_span();
    }
}

/// Split-view (ADR 0044) counterpart of [`diff_pane_lines`]: the same
/// hunk-header scaffold, but each hunk's body is paired via
/// [`crate::diff_shape::pair_hunk_lines`] into old-side/new-side columns
/// instead of one interleaved column. Returns `(left, right)`, each the
/// same length — [`crate::diff_shape::SplitRow`]'s own invariant (one row
/// per source [`DiffLine`]) means every hunk contributes the same row
/// count here as it does to [`diff_pane_lines`].
pub(crate) fn diff_pane_split_rows(
    hunks: &[AttributedHunk],
    highlighted_file: Option<&HighlightedFile>,
    annotation_markers: &crate::annotation_markers::AnnotationMarkers,
    path: &str,
) -> (Vec<Line<'static>>, Vec<Line<'static>>) {
    let mut left = Vec::new();
    let mut right = Vec::new();
    for (hunk_index, attributed) in hunks.iter().enumerate() {
        if hunk_index > 0 {
            left.push(Line::raw(""));
            right.push(Line::raw(""));
        }
        let header = Line::styled(
            attributed.hunk.header.clone(),
            Style::default().fg(Color::DarkGray),
        );
        left.push(header.clone());
        right.push(header);

        let hunk_highlight =
            highlight::lookup_hunk_highlight_by_index(highlighted_file, attributed.source_index);
        let split_rows = crate::diff_shape::pair_hunk_lines(&attributed.hunk.lines);
        let new_side_lines = new_side_line_numbers(&attributed.hunk);

        for split_row in &split_rows {
            left.push(split_side_line(
                split_row.left.as_ref(),
                split_row.left_index,
                hunk_highlight,
                None,
            ));
            let right_has_annotation = split_row
                .right_index
                .and_then(|index| new_side_lines.get(index).copied().flatten())
                .is_some_and(|line_no| {
                    crate::annotation_markers::line_has_annotation(
                        annotation_markers,
                        path,
                        line_no,
                    )
                });
            right.push(split_side_line(
                split_row.right.as_ref(),
                split_row.right_index,
                hunk_highlight,
                Some(right_has_annotation),
            ));
            // ADR 0100: a thread goes on the side its line is on, with a
            // blank row opposite so the two columns stay row-aligned.
            for thread in attributed.threads_after_split_row(split_row) {
                for line in &thread.lines {
                    let (own, other) = match thread.side {
                        crate::review_threads::ThreadSide::Right => (&mut right, &mut left),
                        crate::review_threads::ThreadSide::Left => (&mut left, &mut right),
                    };
                    own.push(super::thread_lines::thread_line(line));
                    other.push(Line::raw(""));
                }
            }
        }
    }
    (left, right)
}

/// One [`SplitRow`](crate::diff_shape::SplitRow) side's rendered [`Line`] —
/// a blank filler line for a `None` cell, or `diff_line`'s usual rendering
/// looked up by `index` (that side's position in the hunk's original
/// interleaved `lines`, [`crate::diff_shape::SplitRow::left_index`]/
/// `right_index`'s own doc comment).
///
/// `has_annotation` (ADR 0048) is `Some(bool)` on the new-side (right) call, and
/// `None` on the old-side (left) call — split view only marks the new
/// side, matching [`crate::review::AnnotationLocation`]'s own new-side-only
/// anchoring; a `Some` value prefixes the 1-column marker, `None` prefixes
/// nothing at all (the old side keeps its pre-ADR-0048 column layout
/// unchanged).
fn split_side_line(
    line: Option<&DiffLine>,
    index: Option<usize>,
    hunk_highlight: Option<&[Option<Vec<TokenSpan>>]>,
    has_annotation: Option<bool>,
) -> Line<'static> {
    let rendered = match (line, index) {
        (Some(line), Some(index)) => {
            let token_spans = hunk_highlight
                .and_then(|lines| lines.get(index).cloned())
                .flatten();
            diff_line(line, token_spans)
        }
        _ => Line::raw(""),
    };
    match has_annotation {
        Some(has_annotation) => prefix_annotation_marker(rendered, has_annotation),
        None => rendered,
    }
}

/// Builds one display line for a hunk body line, coloring its code tokens
/// per `token_spans` (`None` when highlighting is unavailable for this
/// line — falls back to [`plain_diff_line`], which now also carries the
/// `ADDED_BG`/`REMOVED_BG` tint so a highlighted and an unhighlighted hunk
/// read as the same "this line changed" signal). The `+`/`-` marker glyph
/// itself is always pushed as its own bold-colored span, kept outside of
/// `line.content`'s token coloring so it is never masked by a token span
/// that happens to start at byte 0.
pub(crate) fn diff_line(line: &DiffLine, token_spans: Option<Vec<TokenSpan>>) -> Line<'static> {
    match &token_spans {
        Some(spans) => {
            let bg = match line.kind {
                DiffLineKind::Added => Some(ADDED_BG),
                DiffLineKind::Removed => Some(REMOVED_BG),
                DiffLineKind::Context => None,
            };
            let mut result_spans = vec![marker_span(line.kind, bg)];
            result_spans.extend(styled_content_spans(&line.content, spans, bg));
            Line::from(result_spans)
        }
        None => plain_diff_line(line),
    }
}

/// The fallback line style for a line highlighting could not cover
/// (unknown extension, parse/query failure, or no highlighted file at
/// all): the same `+`/`-`/green/red foreground as the highlighted path,
/// plus the same `ADDED_BG`/`REMOVED_BG` tint — a context line stays
/// unstyled since it carries no diff signal either way.
pub(crate) fn plain_diff_line(line: &DiffLine) -> Line<'static> {
    let content = expand_tabs_text(&line.content);
    match line.kind {
        DiffLineKind::Added => Line::styled(
            format!("+{content}"),
            added_removed_style(DiffLineKind::Added),
        ),
        DiffLineKind::Removed => Line::styled(
            format!("-{content}"),
            added_removed_style(DiffLineKind::Removed),
        ),
        DiffLineKind::Context => Line::raw(format!(" {content}")),
    }
}

/// The fg/bg pair for an `Added`/`Removed` line (ADR 0018: diff signal lives
/// in the background, not just the foreground), used by [`plain_diff_line`].
///
/// Panics on `DiffLineKind::Context`: no caller here ever has a
/// context-kind line to style.
fn added_removed_style(kind: DiffLineKind) -> Style {
    match kind {
        DiffLineKind::Added => Style::default().fg(Color::Green).bg(ADDED_BG),
        DiffLineKind::Removed => Style::default().fg(Color::Red).bg(REMOVED_BG),
        DiffLineKind::Context => {
            unreachable!("plain diff lines are never Context-kind")
        }
    }
}

/// The leading `+`/`-`/` ` marker glyph as its own span: bold green/red for
/// `+`/`-` (unchanged from the pane's original style) with the line's
/// background tint applied so the marker doesn't visually break from the
/// rest of a tinted line; a plain space (no bg) for a context line.
pub(crate) fn marker_span(kind: DiffLineKind, bg: Option<Color>) -> Span<'static> {
    let (glyph, fg) = match kind {
        DiffLineKind::Added => ("+", Some(Color::Green)),
        DiffLineKind::Removed => ("-", Some(Color::Red)),
        DiffLineKind::Context => (" ", None),
    };
    let mut style = Style::default().add_modifier(Modifier::BOLD);
    if let Some(fg) = fg {
        style = style.fg(fg);
    }
    if let Some(bg) = bg {
        style = style.bg(bg);
    }
    Span::styled(glyph, style)
}

#[cfg(test)]
#[path = "diff_pane_tests/mod.rs"]
mod tests;
