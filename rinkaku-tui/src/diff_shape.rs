//! Diff-pane content shaping (ADR 0020, ADR 0027, ADR 0030, ADR 0072, ADR
//! 0074): given the row currently selected in the entry view (a symbol or a
//! file) plus the already-parsed diff hunks (`crate::diff_view`), decides
//! what the diff pane shows. Per ADR 0072 both symbol-row and file-row
//! selections show the same content — the whole file's hunks, in original
//! `git diff` order, with no per-symbol grouping; a symbol selection only
//! changes where the pane auto-scrolls to
//! ([`scroll_target_line_for_symbol`]). ADR 0030 adds the mirror image —
//! [`symbol_id_for_scroll_line`] resolves a scroll offset back to the symbol
//! owning the row at that offset, so `crate::run_app` can sync the tree
//! cursor when the reviewer scrolls the pane manually.
//!
//! Both directions resolve at *row* granularity, not whole-hunk granularity
//! (ADR 0074): every rendered row carries the new-side line coordinate it
//! sits at (`diff_rows`), so the several symbols a single large hunk
//! commonly covers each get their own distinct scroll target instead of
//! collapsing onto that hunk's header row.
//!
//! Those same coordinates carve the body into read-through claims
//! ([`read_through_claim`], ADR 0088's 2026-09-15 amendment): one
//! contiguous span per tree row, tiling the whole body so that walking a
//! file's row and its symbol rows pages every rendered row exactly once.
//!
//! Pure and free of `ratatui` types, mirroring every other view-model in
//! this crate (`crate::tree`/`crate::nav`/`crate::detail`/`crate::blast_radius`):
//! `Report` + `&[FileHunks]` + a selection in, plain [`DiffPaneContent`]
//! data out. `crate::run_app` computes this once per handled key (the same
//! cache-on-selection-change discipline `crate::app::App::selected_blast_radius_view`'s
//! own doc comment already establishes, after that pane's own past
//! per-frame recompute bug — see this crate's `lib.rs` regression test);
//! `crate::ui::draw` must not call it, for the identical reason
//! `ui::draw` must not call `App::selected_blast_radius_view` either.

use crate::app::{DiffTarget, DiffViewMode};
use crate::comment_markdown::{CommentLine, thread_lines};
use crate::diff_view::{
    DiffLineKind, FileHunks, Hunk, file_hunks, hunk_header_position, new_side_positions,
};
use crate::review_threads::{ThreadIndex, ThreadSide};
pub use crate::split_pairing::{SplitRow, pair_hunk_lines};
use rinkaku_core::diff::LineRange;
use rinkaku_core::render::Report;

/// One [`Hunk`], cloned out of the original [`FileHunks`] into
/// [`DiffPaneContent::File`] (this module's own doc comment on why
/// cloning, not borrowing), plus its `source_index` — its position in that
/// original `FileHunks::hunks` slice. `crate::highlight::lookup_hunk_highlight_by_index`
/// looks up a hunk's precomputed highlight by this index rather than
/// pointer identity, since a clone breaks the pointer identity
/// `crate::highlight::lookup_hunk_highlight` otherwise relies on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttributedHunk {
    pub source_index: usize,
    pub hunk: Hunk,
    /// Review threads drawn inside this hunk (ADR 0100), already rendered to
    /// their open or folded lines — empty outside `--pr` mode, and in any
    /// content built without [`attach_review_threads`].
    pub threads: Vec<PlacedThread>,
}

/// A review thread placed under one line of a hunk (ADR 0100).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedThread {
    /// Index into the hunk's `lines` of the line the thread sits under.
    pub after_line: usize,
    pub side: ThreadSide,
    /// The thread as drawn: one folded line, or the open thread in full.
    pub lines: Vec<CommentLine>,
}

impl AttributedHunk {
    /// The threads drawn under unified-view row `line_index`.
    pub fn threads_after_line(&self, line_index: usize) -> impl Iterator<Item = &PlacedThread> {
        self.threads
            .iter()
            .filter(move |thread| thread.after_line == line_index)
    }

    /// The threads drawn under split-view row `row`: a new-side thread
    /// follows the row showing its line on the right, an old-side one the
    /// row showing it on the left.
    pub fn threads_after_split_row<'a>(
        &'a self,
        row: &'a SplitRow,
    ) -> impl Iterator<Item = &'a PlacedThread> + 'a {
        self.threads.iter().filter(move |thread| match thread.side {
            ThreadSide::Right => row.right_index == Some(thread.after_line),
            ThreadSide::Left => row.left_index == Some(thread.after_line),
        })
    }
}

/// The diff pane's fully shaped content for the current selection —
/// what `crate::ui::draw_diff_pane` renders, computed once by
/// `crate::run_app` and handed in rather than recomputed per draw.
///
/// Per ADR 0072 there is exactly one non-empty shape: the whole file's
/// hunks in original order. Symbol vs. file selection differ only in
/// initial scroll target ([`scroll_target_line_for_symbol`]), not in what
/// content is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffPaneContent {
    /// Nothing to show: no row selected, a directory row (no diff-specific
    /// content of its own — `App::selected_diff_target`'s own doc comment),
    /// or (defensively) a mismatch between `report` and the diff text.
    Empty,
    /// A file's hunks, in original `git diff` order.
    File(Vec<AttributedHunk>),
}

/// One rendered row of the diff pane's scrollable body, in the exact order
/// `crate::ui::diff_pane`'s `diff_pane_lines`/`diff_pane_split_rows`
/// emit them — the unit `crate::app::App::right_pane_scroll` counts in
/// (ADR 0052: logical lines, before `crate::ui::wrap_lines`' width-based
/// wrapping).
///
/// Each variant carries the *new-side line coordinate* the row sits at,
/// which is what makes both scroll-sync directions row-precise rather than
/// hunk-precise (ADR 0074). `None` where there is no coordinate to carry: a
/// separator row belongs to no hunk, a split-view filler row shows no line
/// at all, and a hunk whose header this parser could not read has no
/// new-side start to count from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffRow {
    /// The blank line rendered between two hunks.
    Separator,
    /// A hunk's own `@@` header row.
    Header(Option<usize>),
    /// One of a hunk's body rows.
    Body(Option<usize>),
    /// A line of a review thread (ADR 0100), at the coordinate of the row
    /// it sits under — so scroll sync and read-through treat a thread as
    /// part of the code it is about.
    Comment(Option<usize>),
}

impl DiffRow {
    fn new_side_position(self) -> Option<usize> {
        match self {
            DiffRow::Separator => None,
            DiffRow::Header(position) | DiffRow::Body(position) | DiffRow::Comment(position) => {
                position
            }
        }
    }
}

/// Every rendered row of `content`'s scrollable body, indexed by the same
/// logical-line offset `App::right_pane_scroll` holds — the one layout walk
/// [`hunk_start_lines`], [`scroll_target_line_for_symbol`], and
/// [`symbol_id_for_scroll_line`] all resolve against, kept in one place so a
/// change to the rendered layout only has to be mirrored here once.
///
/// `view_mode` must be the mode the pane *actually rendered* in
/// (`crate::ui::DrawOutcome::effective_diff_view_mode`, which already folds
/// in ADR 0044 decision 7's narrow-terminal fallback), not the requested
/// one. The two modes render the same number of rows per hunk — that is
/// `crate::split_pairing::pair_hunk_lines`' one-row-per-input-line invariant
/// (ADR 0044 decision 4) — but *not* the same content per row: a matched
/// removed/added pair merges two source lines onto one row and pushes its
/// filler row to the end of the run, so a hunk's nth split row and its nth
/// unified row show different lines as soon as the hunk contains a replace
/// run. Equal row counts were all ADR 0072's whole-hunk rule ever needed;
/// row-precise coordinates need the modes told apart.
///
/// Mirrors `diff_pane_lines`/`diff_pane_split_rows`'s own row emission by
/// hand rather than reusing either function, since this module must stay
/// free of `ratatui` types (module doc comment) — the same trade
/// `crate::order`'s own doc comment already accepts for its deliberately
/// duplicated Tarjan SCC implementation.
fn diff_rows(content: &DiffPaneContent, view_mode: DiffViewMode) -> Vec<DiffRow> {
    let hunks: &[AttributedHunk] = match content {
        DiffPaneContent::Empty => &[],
        DiffPaneContent::File(hunks) => hunks,
    };

    let mut rows = Vec::new();
    for (index, attributed) in hunks.iter().enumerate() {
        if index > 0 {
            rows.push(DiffRow::Separator);
        }
        rows.push(DiffRow::Header(hunk_header_position(&attributed.hunk)));

        let positions = new_side_positions(&attributed.hunk);
        match view_mode {
            DiffViewMode::Unified => {
                for (line_index, position) in positions.iter().copied().enumerate() {
                    rows.push(DiffRow::Body(position));
                    for thread in attributed.threads_after_line(line_index) {
                        rows.extend(thread.lines.iter().map(|_| DiffRow::Comment(position)));
                    }
                }
            }
            DiffViewMode::Split => {
                for split_row in pair_hunk_lines(&attributed.hunk.lines) {
                    // The new side is what a symbol's `LineRange` is
                    // expressed in, so it wins when the row shows both;
                    // an old-side-only row falls back to the line its
                    // removal precedes (`new_side_positions`), the same
                    // coordinate that row carries in unified view.
                    let index = split_row.right_index.or(split_row.left_index);
                    let position = index.and_then(|index| positions[index]);
                    rows.push(DiffRow::Body(position));
                    for thread in attributed.threads_after_split_row(&split_row) {
                        rows.extend(thread.lines.iter().map(|_| DiffRow::Comment(position)));
                    }
                }
            }
        }
    }
    rows
}

/// The logical-line offset (before `crate::ui::wrap_lines`' width-based
/// wrapping — the same "one requested-scroll unit" `App::right_pane_scroll`
/// already operates in) where each hunk in `content` starts, in the exact
/// order `crate::ui::draw_diff_pane`/`diff_pane_lines` renders them — used
/// by `crate::run_app`'s `]c`/`[c` (`InputKey::NextHunk`/`PrevHunk`)
/// handling to jump the scroll offset to a hunk boundary.
pub fn hunk_start_lines(content: &DiffPaneContent) -> Vec<usize> {
    // Mode-independent, unlike the two row-precise lookups: a hunk's header
    // row index depends only on how many rows precede it, and both modes
    // render the same count per hunk ([`diff_rows`]' own doc comment). The
    // cheaper unified walk therefore gives the same answer as the split one
    // without running `pair_hunk_lines`' alignment DP.
    diff_rows(content, DiffViewMode::Unified)
        .iter()
        .enumerate()
        .filter(|(_, row)| matches!(row, DiffRow::Header(_)))
        .map(|(line, _)| line)
        .collect()
}

/// The logical-line offset (same "requested-scroll unit" [`hunk_start_lines`]
/// uses) to auto-scroll to when `symbol_range` is selected: the *first*
/// rendered row (render order) whose own new-side coordinate falls inside
/// `symbol_range`.
///
/// Row-precise rather than hunk-precise (ADR 0074): a single hunk routinely
/// covers several symbols — a whole new file arrives as one hunk, and any
/// hunk with generous context spans its neighbours — so returning the
/// enclosing hunk's header row made every symbol under that hunk share one
/// target, and moving the tree cursor between them scrolled the pane
/// nowhere. Resolving the row instead gives each symbol the offset its own
/// lines start at. A symbol that starts exactly where its hunk does still
/// resolves to that hunk's header row, since the header shares its first
/// body line's coordinate ([`crate::diff_view::hunk_header_position`]) —
/// the `@@` line stays on screen wherever it is genuinely the start of what
/// was selected.
///
/// Because a `Removed` row carries the line it immediately *precedes*
/// ([`crate::diff_view::new_side_positions`]), a changed signature's `-`
/// line resolves to the same coordinate as the `+` line replacing it, so
/// the target lands on the first of the pair rather than one row past it.
///
/// Returns `None` when `content` is [`DiffPaneContent::Empty`] or no row
/// falls inside `symbol_range` — the caller falls back to leaving the
/// scroll position unchanged (equivalent to landing at the top of the
/// already-fully-shown file, ADR 0072's "nothing to scroll to is not a
/// dead end" consequence).
pub fn scroll_target_line_for_symbol(
    content: &DiffPaneContent,
    symbol_range: LineRange,
    view_mode: DiffViewMode,
) -> Option<usize> {
    diff_rows(content, view_mode)
        .iter()
        .position(|row| row_is_within(*row, symbol_range))
}

/// The mirror image of [`scroll_target_line_for_symbol`] (ADR 0030): given
/// `scroll_line` (the same "requested-scroll unit" both that function and
/// [`hunk_start_lines`] use — [`crate::app::App::right_pane_scroll`]'s own
/// value), resolves the row at that offset to its new-side coordinate and
/// returns the id of the *first* symbol in `symbols` (source order) whose
/// range contains it — the same row-precise coordinate
/// [`scroll_target_line_for_symbol`] targets in the opposite direction, so
/// the two stay round-trip consistent (ADR 0074).
///
/// A row with no coordinate of its own (the blank separator between two
/// hunks, or a hunk whose header this parser could not read) resolves to
/// the nearest preceding row that has one, so a scroll position parked on a
/// separator still belongs to the hunk above it. An overscroll past the last
/// row clamps to that row rather than resolving to nothing, preserving ADR
/// 0030 decision 3's open-ended span for the final hunk.
///
/// Returns `None` when: `content` is [`DiffPaneContent::Empty`]; no row at
/// or before `scroll_line` carries a coordinate; or no symbol's range
/// contains it — `crate::run_app`'s caller treats all three as ADR 0030
/// decision 3 always has (leave the tree cursor untouched rather than
/// guess).
pub fn symbol_id_for_scroll_line<'a>(
    content: &DiffPaneContent,
    scroll_line: usize,
    symbols: &'a [(String, LineRange)],
    view_mode: DiffViewMode,
) -> Option<&'a str> {
    let rows = diff_rows(content, view_mode);
    let last_row = rows.len().checked_sub(1)?;
    let position = rows[..=scroll_line.min(last_row)]
        .iter()
        .rev()
        .find_map(|row| row.new_side_position())?;
    symbols
        .iter()
        .find(|(_, range)| range.start <= position && position <= range.end)
        .map(|(id, _)| id.as_str())
}

/// Whether `row`'s own new-side coordinate falls inside `range`
/// (1-based inclusive, [`LineRange`]'s own convention). A row with no
/// coordinate belongs to no symbol.
fn row_is_within(row: DiffRow, range: LineRange) -> bool {
    row.new_side_position()
        .is_some_and(|position| range.start <= position && position <= range.end)
}

/// Every logical-line offset (same "requested-scroll unit"
/// [`scroll_target_line_for_symbol`] resolves in) of a *body* row whose own
/// new-side coordinate falls inside `symbol_range` — the rows
/// `crate::ui::diff_pane`'s range-bar marker paints, so the whole extent of
/// the selected symbol reads as one continuous bar rather than a single
/// target line.
///
/// Restricted to [`DiffRow::Body`] on purpose: a hunk's `@@` header row can
/// share its first body line's coordinate ([`crate::diff_view::hunk_header_position`]),
/// which would otherwise pull the header into the marked set even though it
/// carries no gutter column of its own (ADR 0048's 1-column gutter is a
/// hunk-body-only layout) and the separator between hunks belongs to no
/// symbol at all.
///
/// Ascending order and free of duplicates by construction: [`diff_rows`]
/// visits each rendered row exactly once, in render order.
pub fn marked_body_rows(
    content: &DiffPaneContent,
    symbol_range: LineRange,
    view_mode: DiffViewMode,
) -> Vec<usize> {
    diff_rows(content, view_mode)
        .iter()
        .enumerate()
        .filter(|(_, row)| matches!(row, DiffRow::Body(Some(position)) if symbol_range.start <= *position && *position <= symbol_range.end))
        .map(|(line, _)| line)
        .collect()
}

/// Which row's read-through claim [`read_through_claim`] should return —
/// the two row kinds that reach the Diff pane with content to show
/// (`crate::app::App::selected_diff_target`: a present symbol row, or a
/// file row).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadThroughSelection {
    /// The file's own row. Claims the rows above its first symbol's start
    /// — the whole body when the file yields no symbols at all, nothing
    /// when a symbol already starts at the first row.
    FileRow,
    /// A present symbol row, identified by the symbol's range. Claims its
    /// own start through the row before the next symbol's start.
    Symbol(LineRange),
}

/// Every rendered row of `content` that `selection`'s row is responsible
/// for reading through (ADR 0088's 2026-09-15 amendment) — the row set
/// `crate::ui::scroll::marked_rows_outside_viewport` counts against, and a
/// superset of the selected symbol's own [`marked_body_rows`].
///
/// The body is partitioned into one contiguous claim per *claim start* —
/// the row [`scroll_target_line_for_symbol`] auto-scrolls to for each of
/// `symbol_ranges` — preceded by the file row's own claim, from row 0 up
/// to the first of those starts. Each claim runs to the next start, so the
/// claims tile the whole body: walking a file's row and then its symbol
/// rows brings every rendered row on screen, and brings none of them
/// twice. That is the property the read-through motion exists for, and
/// what a symbol-scoped row set could not give — the rows no symbol's
/// range covers (imports, a file's leading comment, a top-level constant,
/// a removed block) belong to no claim under it, so the walk never paged
/// them into view.
///
/// Claims are keyed on the *start row* rather than on the symbol, so two
/// symbols resolving to the same start (overlapping or nested ranges)
/// share one claim instead of the later one silently claiming nothing.
/// `symbol_ranges` may arrive in any order — the starts are sorted here,
/// since a `Report`'s symbol order is not the diff's row order.
///
/// Returns an empty `Vec` when there is nothing for this row to read:
/// a [`DiffPaneContent::Empty`] pane, a [`ReadThroughSelection::Symbol`]
/// whose range no rendered row falls inside (the same "no principled
/// target" case [`scroll_target_line_for_symbol`] returns `None` for), or
/// a [`ReadThroughSelection::FileRow`] whose first symbol already starts
/// at row 0.
pub fn read_through_claim(
    content: &DiffPaneContent,
    symbol_ranges: &[LineRange],
    selection: ReadThroughSelection,
    view_mode: DiffViewMode,
) -> Vec<usize> {
    let rows = diff_rows(content, view_mode);
    let mut starts: Vec<usize> = symbol_ranges
        .iter()
        .filter_map(|range| rows.iter().position(|row| row_is_within(*row, *range)))
        .collect();
    starts.sort_unstable();
    starts.dedup();

    let claim = match selection {
        ReadThroughSelection::FileRow => 0..starts.first().copied().unwrap_or(rows.len()),
        ReadThroughSelection::Symbol(range) => {
            let Some(start) = rows.iter().position(|row| row_is_within(*row, range)) else {
                return Vec::new();
            };
            let end = starts
                .iter()
                .copied()
                .find(|next| *next > start)
                .unwrap_or(rows.len());
            start..end
        }
    };
    claim.collect()
}

/// Builds the diff pane's shaped content for `target` (`None` mirrors
/// `App::selected_diff_target` returning `None` — nothing selected, or a
/// directory row). `diff_files` is the whole diff already parsed once by
/// `crate::run_app` (`crate::diff_view::parse_diff_hunks`), not re-parsed
/// here.
///
/// Per ADR 0072 both symbol-row and file-row selections produce the same
/// flat, original-order hunk list; a symbol selection is expressed by
/// `App::selected_diff_focus` (a separate accessor) and applied by
/// `crate::run_app` as an auto-scroll target, not by shaping the content
/// differently here.
pub fn build_diff_pane_content(
    _report: &Report,
    diff_files: &[FileHunks],
    target: Option<&DiffTarget>,
) -> DiffPaneContent {
    match target {
        None => DiffPaneContent::Empty,
        Some(DiffTarget::File { path }) => build_file_content(diff_files, path),
    }
}

fn build_file_content(diff_files: &[FileHunks], path: &str) -> DiffPaneContent {
    let Some(file_hunks) = file_hunks(diff_files, path) else {
        return DiffPaneContent::Empty;
    };
    if file_hunks.hunks.is_empty() {
        return DiffPaneContent::Empty;
    }

    let hunks = file_hunks
        .hunks
        .iter()
        .enumerate()
        .map(|(source_index, hunk)| AttributedHunk {
            source_index,
            hunk: hunk.clone(),
            threads: Vec::new(),
        })
        .collect();
    DiffPaneContent::File(hunks)
}

/// Places `path`'s review threads (ADR 0100) under the lines they are
/// attached to: open in full when the thread's line falls inside
/// `open_range` (the symbol under the cursor, unless the reviewer folded
/// it with `z`), folded to one line otherwise. A thread whose line no hunk
/// shows is left out — the diff only has room for what it displays.
pub fn attach_review_threads(
    content: DiffPaneContent,
    threads: &ThreadIndex,
    path: &str,
    open_range: Option<LineRange>,
) -> DiffPaneContent {
    let DiffPaneContent::File(mut hunks) = content else {
        return content;
    };
    for thread in threads.on_path(path) {
        let Some(line) = thread.line else { continue };
        let Some((hunk, after_line)) = hunks.iter_mut().find_map(|attributed| {
            line_index_on_side(&attributed.hunk, thread.side, line).map(|index| (attributed, index))
        }) else {
            continue;
        };
        let start = thread.start_line.unwrap_or(line);
        let commented: Vec<String> = (start..=line)
            .filter_map(|number| {
                line_index_on_side(&hunk.hunk, thread.side, number)
                    .map(|index| hunk.hunk.lines[index].content.clone())
            })
            .collect();
        let open = thread.side == ThreadSide::Right
            && open_range.is_some_and(|range| range.start <= line && line <= range.end);
        let comments: Vec<(String, String)> = thread
            .comments
            .iter()
            .map(|comment| (comment.author.clone(), comment.body.clone()))
            .collect();
        hunk.threads.push(PlacedThread {
            after_line,
            side: thread.side,
            lines: thread_lines(&comments, &commented, open),
        });
    }
    DiffPaneContent::File(hunks)
}

/// The index into `hunk.lines` of the line numbered `line` on `side`: a
/// context or added line on the new side, a context or removed line on the
/// old side.
fn line_index_on_side(hunk: &Hunk, side: ThreadSide, line: usize) -> Option<usize> {
    let mut number = match side {
        ThreadSide::Right => hunk_header_position(hunk)?,
        ThreadSide::Left => old_side_start(hunk)?,
    };
    for (index, diff_line) in hunk.lines.iter().enumerate() {
        let on_side = match side {
            ThreadSide::Right => diff_line.kind != DiffLineKind::Removed,
            ThreadSide::Left => diff_line.kind != DiffLineKind::Added,
        };
        if !on_side {
            continue;
        }
        if number == line {
            return Some(index);
        }
        number += 1;
    }
    None
}

/// The old-side start line of `hunk`, read from its `@@ -a,b +c,d @@`
/// header.
fn old_side_start(hunk: &Hunk) -> Option<usize> {
    let rest = hunk.header.strip_prefix("@@ -")?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// The distinct changed-line ranges across `hunks`, for the Diff pane
/// header's `range:` line ([`crate::ui::diff_pane::diff_pane_header_lines`]).
///
/// A pure-deletion hunk's `new_range` is a deliberately zero-width
/// `(start, start - 1)` (see [`crate::diff_view::Hunk::new_range`]'s own
/// doc comment) — excluded here, since there is no visible line span to
/// name a *range* for.
///
/// Sorted and deduped so a file whose hunks repeat a range (not possible
/// today since each hunk contributes at most one range, but cheap
/// insurance against a future caller passing the same hunk twice) still
/// produces one entry per distinct new-side span.
pub fn changed_line_ranges(hunks: &[&Hunk]) -> Vec<(usize, usize)> {
    let mut ranges: Vec<(usize, usize)> = hunks
        .iter()
        .filter_map(|hunk| hunk.new_range)
        .filter(|(start, end)| start <= end)
        .collect();
    ranges.sort_unstable();
    ranges.dedup();
    ranges
}

#[cfg(test)]
#[path = "diff_shape_tests/mod.rs"]
mod tests;
