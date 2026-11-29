//! Fetches a PR's review threads for the TUI (ADR 0100) through
//! `gh api graphql`: GraphQL's `reviewThreads` carries `isResolved` and
//! `isOutdated`, which the REST comments endpoint does not. Threads are
//! paged 100 at a time; comments beyond the first 100 of one thread are
//! not fetched.

use rinkaku_tui::review::PrContext;
use rinkaku_tui::review_threads::{ReviewThread, ThreadComment, ThreadSide};
use serde::Deserialize;

const QUERY: &str = "query($owner: String!, $name: String!, $number: Int!, $cursor: String) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      reviewThreads(first: 100, after: $cursor) {
        pageInfo { hasNextPage endCursor }
        nodes {
          isResolved isOutdated path line startLine diffSide
          comments(first: 100) { nodes { author { login } body } }
        }
      }
    }
  }
}";

/// Every review thread of the PR `ctx` names, in GitHub's order.
pub(crate) fn fetch_review_threads(ctx: &PrContext) -> anyhow::Result<Vec<ReviewThread>> {
    let mut threads = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut command = std::process::Command::new("gh");
        command.args([
            "api",
            "graphql",
            "-f",
            &format!("query={QUERY}"),
            "-F",
            &format!("owner={}", ctx.owner),
            "-F",
            &format!("name={}", ctx.repo),
            "-F",
            &format!("number={}", ctx.number),
        ]);
        if let Some(cursor) = &cursor {
            command.args(["-f", &format!("cursor={cursor}")]);
        }
        let output = command.output()?;
        if !output.status.success() {
            anyhow::bail!(
                "gh api graphql (review threads) failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let page = parse_page(&String::from_utf8(output.stdout)?)?;
        threads.extend(page.threads);
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => return Ok(threads),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Page {
    threads: Vec<ReviewThread>,
    next_cursor: Option<String>,
}

#[derive(Deserialize)]
struct Response {
    data: Data,
}

#[derive(Deserialize)]
struct Data {
    repository: Repository,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repository {
    pull_request: PullRequest,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullRequest {
    review_threads: GqlConnection<ThreadNode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlConnection<T> {
    #[serde(default)]
    page_info: Option<PageInfo>,
    nodes: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadNode {
    is_resolved: bool,
    is_outdated: bool,
    path: String,
    line: Option<usize>,
    start_line: Option<usize>,
    diff_side: String,
    comments: GqlConnection<CommentNode>,
}

#[derive(Deserialize)]
struct CommentNode {
    author: Option<Author>,
    body: String,
}

#[derive(Deserialize)]
struct Author {
    login: String,
}

/// Parses one page of the GraphQL response. A deleted account's comment
/// has no author; it is shown as `ghost`, GitHub's own name for it.
fn parse_page(json: &str) -> anyhow::Result<Page> {
    let response: Response = serde_json::from_str(json)?;
    let connection = response.data.repository.pull_request.review_threads;
    let next_cursor = connection
        .page_info
        .filter(|info| info.has_next_page)
        .and_then(|info| info.end_cursor);
    let threads = connection
        .nodes
        .into_iter()
        .map(|node| ReviewThread {
            path: node.path,
            line: node.line,
            start_line: node.start_line,
            side: if node.diff_side == "LEFT" {
                ThreadSide::Left
            } else {
                ThreadSide::Right
            },
            is_resolved: node.is_resolved,
            is_outdated: node.is_outdated,
            comments: node
                .comments
                .nodes
                .into_iter()
                .map(|comment| ThreadComment {
                    author: comment
                        .author
                        .map_or_else(|| "ghost".to_string(), |author| author.login),
                    body: comment.body,
                })
                .collect(),
        })
        .collect();
    Ok(Page {
        threads,
        next_cursor,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn should_parse_a_page_of_review_threads() {
        let json = r#"{"data":{"repository":{"pullRequest":{"reviewThreads":{
            "pageInfo":{"hasNextPage":true,"endCursor":"abc"},
            "nodes":[{"isResolved":false,"isOutdated":false,"path":"src/lib.rs",
              "line":12,"startLine":null,"diffSide":"RIGHT",
              "comments":{"nodes":[
                {"author":{"login":"alice"},"body":"Fix?"},
                {"author":null,"body":"gone"}]}}]}}}}}"#;

        let actual = parse_page(json).expect("valid page");

        assert_eq!(
            Page {
                threads: vec![ReviewThread {
                    path: "src/lib.rs".to_string(),
                    line: Some(12),
                    start_line: None,
                    side: ThreadSide::Right,
                    is_resolved: false,
                    is_outdated: false,
                    comments: vec![
                        ThreadComment {
                            author: "alice".to_string(),
                            body: "Fix?".to_string(),
                        },
                        ThreadComment {
                            author: "ghost".to_string(),
                            body: "gone".to_string(),
                        },
                    ],
                }],
                next_cursor: Some("abc".to_string()),
            },
            actual
        );
    }

    #[test]
    fn should_stop_paging_when_there_is_no_next_page() {
        let json = r#"{"data":{"repository":{"pullRequest":{"reviewThreads":{
            "pageInfo":{"hasNextPage":false,"endCursor":"abc"},"nodes":[]}}}}}"#;

        let actual = parse_page(json).expect("valid page");

        assert_eq!(
            Page {
                threads: vec![],
                next_cursor: None,
            },
            actual
        );
    }
}
