//! A PR's GitHub review threads (ADR 0100): the plain data `rinkaku`'s
//! composition root fetches once at startup and hands to the TUI, and the
//! pure questions the TUI asks of it — which threads are worth drawing, and
//! which symbol each one belongs to.
//!
//! Fetching is IO and lives in `rinkaku` (`github::threads`); nothing here
//! touches the network.

use rinkaku_core::render::Report;
use std::collections::HashMap;

/// Which side of the diff a thread is attached to, as GitHub's `diffSide`
/// reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadSide {
    /// The old (base) side: a removed or context line, numbered as before.
    Left,
    /// The new (head) side: an added or context line, numbered as after.
    Right,
}

/// One comment in a thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadComment {
    pub author: String,
    /// The comment's raw Markdown body.
    pub body: String,
}

/// One review thread: the first comment and its replies, on one line (or a
/// line range) of one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewThread {
    pub path: String,
    /// The line the thread is attached to at the PR head, on [`Self::side`].
    /// `None` when GitHub no longer maps it onto the head (outdated).
    pub line: Option<usize>,
    /// The first line of a multi-line thread, `None` for a single line.
    pub start_line: Option<usize>,
    pub side: ThreadSide,
    pub is_resolved: bool,
    pub is_outdated: bool,
    pub comments: Vec<ThreadComment>,
}

impl ReviewThread {
    /// Whether the TUI draws this thread at all (ADR 0100): resolved and
    /// outdated threads are only counted, and a thread with no comment or
    /// no line has nothing to draw or nowhere to draw it.
    pub fn is_shown(&self) -> bool {
        !self.is_resolved && !self.is_outdated && self.line.is_some() && !self.comments.is_empty()
    }
}

/// The shown threads, indexed by the symbol each belongs to, plus the
/// resolved count for the pane title.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ThreadIndex {
    threads: Vec<ReviewThread>,
    by_symbol: HashMap<String, Vec<usize>>,
    resolved: usize,
}

impl ThreadIndex {
    /// Attributes every shown thread to a symbol of its file: the
    /// innermost symbol whose range holds the thread's line, else the
    /// symbol ending nearest above it, else the file's first symbol. A
    /// thread on a file with no symbols belongs to none, and is drawn but
    /// never counted as unread — nothing could ever mark it read.
    ///
    /// Attribution reads new-side ranges; a left-side thread's old-side
    /// line is close enough for this, since it only decides which symbol a
    /// thread is listed under, not where it is drawn.
    pub fn new(report: &Report, threads: Vec<ReviewThread>) -> Self {
        let resolved = threads.iter().filter(|thread| thread.is_resolved).count();
        let threads: Vec<ReviewThread> =
            threads.into_iter().filter(ReviewThread::is_shown).collect();
        let mut by_symbol: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, thread) in threads.iter().enumerate() {
            let Some(line) = thread.line else { continue };
            if let Some(id) = owning_symbol(report, &thread.path, line) {
                by_symbol.entry(id).or_default().push(index);
            }
        }
        Self {
            threads,
            by_symbol,
            resolved,
        }
    }

    /// Every shown thread on `path`.
    pub fn on_path<'a>(&'a self, path: &'a str) -> impl Iterator<Item = &'a ReviewThread> + 'a {
        self.threads
            .iter()
            .filter(move |thread| thread.path == path)
    }

    /// How many shown threads belong to symbol `id`.
    pub fn count_for_symbol(&self, id: &str) -> usize {
        self.by_symbol.get(id).map_or(0, Vec::len)
    }

    /// Shown threads whose symbol is not in `checked` — ADR 0100's
    /// "unread": a thread is read once its symbol is checked off.
    pub fn unread(&self, is_checked: impl Fn(&str) -> bool) -> usize {
        self.by_symbol
            .iter()
            .filter(|(id, _)| !is_checked(id))
            .map(|(_, threads)| threads.len())
            .sum()
    }

    pub fn resolved(&self) -> usize {
        self.resolved
    }

    pub fn is_empty(&self) -> bool {
        self.threads.is_empty() && self.resolved == 0
    }
}

fn owning_symbol(report: &Report, path: &str, line: usize) -> Option<String> {
    let file = report.files.iter().find(|file| file.path == path)?;
    let innermost = file
        .symbols
        .iter()
        .filter(|symbol| symbol.range.start <= line && line <= symbol.range.end)
        .min_by_key(|symbol| symbol.range.end - symbol.range.start);
    let nearest_above = || {
        file.symbols
            .iter()
            .filter(|symbol| symbol.range.end < line)
            .max_by_key(|symbol| symbol.range.end)
    };
    innermost
        .or_else(nearest_above)
        .or_else(|| file.symbols.first())
        .map(|symbol| symbol.id.clone())
}

#[cfg(test)]
#[path = "review_threads_tests.rs"]
mod tests;
