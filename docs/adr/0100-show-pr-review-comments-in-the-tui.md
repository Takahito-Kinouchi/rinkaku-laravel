# 0100. Show a PR's review comments where they were written

Date: 2026-11-19

## Status

Accepted. Implemented in stages; each stage's commit names the part it
implements.

## Context

In `--pr` mode the TUI shows the PR's diff, but not what reviewers have
already said about it. To read a thread the reviewer leaves the TUI for
github.com, finds the same line again, and comes back — a context switch
of exactly the kind ADR 0099 set out to remove for a reader with a very
small working-memory budget.

Review comments are rarely one line. They hold headings, bullet lists,
checklists, quotes, links, code blocks and GitHub's `suggestion` blocks.
Shown raw, the Markdown markup is harder to read than the code around
it; shown in full everywhere, a few long threads bury the diff.

The design was settled against a mock drawn on the real TUI screen, one
question at a time.

## Decision

### Where and how much

- A thread is drawn **directly below the diff line it is attached to**,
  in both unified and split view.
- Threads on the **symbol under the cursor open in full**; every other
  thread is **one line**: its gist, then `…+N lines · N replies` for
  what is folded away. Nothing has to be pressed to read what is in focus, and
  what is out of focus stays visible as a single line instead of
  disappearing.
- `z` flips the open/closed state of the current symbol's threads — the
  exception, not the way to read.
- The tree marks a symbol row with `❝N` (its thread count) and the pane
  title counts unread and resolved threads. A thread counts as read once
  its symbol is checked off with `space` (ADR 0099 decision 4).
- `❝` is a new mark with one meaning — a GitHub review thread — kept
  apart from `✎`, the reviewer's own local notes (ADR 0099 decision 7).

### What is left out

- **Resolved** threads and **outdated** threads (whose line no longer
  exists at the PR head) are not drawn; the title still counts resolved
  ones so they do not look lost.
- **No replying** from the TUI. Writing a reply is the context switch
  this design avoids; a reply goes into a `✎` note and out through the
  existing export.

### Markdown rendering

Comment bodies are rendered, not shown raw:

| Markdown | Drawn as |
| --- | --- |
| `-` / `*` / `1.` list items | `•` / `1.`, continuation lines indented |
| `- [ ]` / `- [x]` | `[ ]` / `[x]` |
| `#`…`######` headings | the text, bold |
| `**bold**` / `*emphasis*` | bold / the text |
| `` `code` `` | code-colored |
| fenced code block | code-colored lines, at most 8, then `…+N lines` |
| `> quote` | dim, prefixed `│` |
| `[text](url)` | the text, underlined; the URL hidden |
| images | `[image]` |
| raw HTML | tags dropped |
| `@user` | bold |
| ```` ```suggestion ```` | **a diff**: the commented line(s) as `-`, the suggestion as `+` |

The folded one-line gist is the first meaningful line with the markup
stripped: a heading's text; for a list, `• first item …+N items`; for a
body that is only a code block or a suggestion, `[code <lang> N lines]`
/ `[suggestion] N lines`. Like the rest of the TUI's chrome these labels
are English; the help overlay's explanation of them is localized.

Parsing uses `pulldown-cmark`, a widely used pure-Rust CommonMark parser.
The repository already depends on `tree-sitter-md`, but that grammar
splits block and inline structure across two parsers and yields a
syntax tree to walk by hand; an event stream is the shape a renderer
wants, so the extra dependency buys a much smaller and clearer renderer.

### Architecture

- **Fetching is IO and stays at the boundary.** `rinkaku`'s `main.rs`
  fetches the PR's review threads once, through `gh api graphql`
  (`reviewThreads` carries `isResolved`/`isOutdated`, which the REST
  comments endpoint does not), while the splash screen is up. A failed
  fetch is not fatal: the TUI opens without threads and says so in the
  status line.
- `rinkaku-tui` receives plain data (`ReviewThread`s) through
  `ReviewPorts`, next to the `PrContext` it already gets there. The
  Markdown renderer and the placement logic are pure functions.
- The comment rows are **rows of the diff pane's coordinate model**
  (`diff_shape::diff_rows`), not an overlay drawn on top. Scroll sync,
  read-through, the range bar and hunk jumps all measure that one model,
  so they stay correct with comments in the body.

## Alternatives

- **Comments only in the Detail pane.** The code and the comment would
  be in two places, and the reader would hold one in mind while reading
  the other.
- **All threads open, or all closed, with one toggle.** All open is a
  wall of text; all closed is out of sight and out of mind.
- **Open/close each thread on its own.** Needs a selection cursor in the
  right pane and a decision per thread.
- **Show resolved and outdated threads dimmed.** More to skip past for
  something already settled or no longer attached to any line.
- **Reply from the TUI.** See above.
- **Parse with the existing `tree-sitter-md`.** See above.

## Consequences

- `--pr` mode makes one more `gh` call at startup; with no network or no
  `gh` auth it opens as before, minus the threads.
- A thread's height is part of the diff's row layout, so opening or
  closing threads (moving the cursor to another symbol, or `z`) changes
  the layout. Every row-measuring feature recomputes from the same model
  on the same frame, so it stays consistent, but the scroll position of
  text below an opened thread shifts.
- Threads beyond the first 100 per PR, or comments beyond the first 100
  per thread, are not fetched.
- `pulldown-cmark` joins the dependency tree.
