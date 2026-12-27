//! Offers the search to coding agents over the Model Context Protocol.
//!
//! The protocol runs on standard output, so nothing else may print there.

use std::{fmt::Write, path::Path};

use rmcp::{
    ErrorData, ServerHandler, ServiceExt,
    handler::server::wrapper::Parameters,
    model::{CallToolResult, ContentBlock},
    schemars, tool, tool_handler, tool_router,
    transport::stdio,
};
use serde::Deserialize;
use tokio::sync::Mutex;

use crate::{
    chunk::{KINDS, LANGUAGES},
    error::Error,
    index::{Index, absolute},
    printable,
    search::{Query, Results},
};

const DEFAULT_LIMIT: usize = 5;
const MAX_LIMIT: usize = 20;

#[derive(Debug)]
struct Server {
    index: Index,
    /// The project the agent works in.
    root: String,
    /// Agents send several calls at once. One update at a time is enough.
    updating: Mutex<()>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct SearchInput {
    /// A name in any style (sendWithRetry also finds `send_with_retry`), or a question of three words or more, which also finds code that uses other words.
    query: String,
    /// Only this kind: component, function, class, struct, enum, trait, interface, type, macro, constant or module.
    kind: Option<String>,
    /// Only this language: rust, typescript, javascript or vibe (`.vibe` components).
    language: Option<String>,
    /// Search every indexed project, not only the current one. Set this only when the user asks about their other projects.
    #[serde(default)]
    everywhere: bool,
    /// How many results: 5 by default, 20 at most.
    limit: Option<usize>,
}

/// Runs until the agent closes the connection.
pub(crate) async fn run(index: Index, root: &Path) -> Result<(), Error> {
    let server = Server {
        index,
        root: absolute(root)?,
        updating: Mutex::new(()),
    };
    let running = server.serve(stdio()).await;
    let running = running.map_err(|error| Error::Mcp(error.to_string()))?;
    let stopped = running.waiting().await;
    stopped.map_err(|error| Error::Mcp(error.to_string()))?;
    Ok(())
}

#[tool_router]
impl Server {
    /// Finds functions, types, constants and vibe.js components, best match first. Returns `path:line`, the lines of the whole declaration, and the matching line.
    #[tool(annotations(read_only_hint = true, open_world_hint = false))]
    async fn search(
        &self,
        Parameters(input): Parameters<SearchInput>,
    ) -> Result<CallToolResult, ErrorData> {
        // A failed search is an answer the agent can act on, not a protocol error.
        Ok(match self.answer(input).await {
            Ok(text) => CallToolResult::success(vec![ContentBlock::text(text)]),
            Err(text) => CallToolResult::error(vec![ContentBlock::text(text)]),
        })
    }
}

#[allow(
    unknown_lints,
    clippy::unused_async_trait_impl,
    reason = "the macro writes these functions, and older versions of clippy do not know the lint"
)]
#[tool_handler(
    name = "codescout",
    instructions = "Search code by name or by what it does. For an exact string or a regular expression, grep is the better tool."
)]
impl ServerHandler for Server {}

impl Server {
    async fn answer(&self, input: SearchInput) -> Result<String, String> {
        check("kind", input.kind.as_deref(), &KINDS)?;
        check("language", input.language.as_deref(), &LANGUAGES)?;
        let query = Query {
            text: input.query,
            language: input.language,
            kind: input.kind,
            path: (!input.everywhere).then(|| self.root.clone()),
            limit: input.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT),
        };
        // The agent changes files as it works, so update before each search.
        self.update().await?;
        let results = self.index.search(&query).await.map_err(explain)?;
        Ok(describe(&results, query.path.as_deref()))
    }

    async fn update(&self) -> Result<(), String> {
        let root = Path::new(&self.root);
        if std::env::home_dir().is_some_and(|home| home.starts_with(root)) {
            return Err(format!(
                "{} is not a project directory, so it is not indexed. Start codescout in a project.",
                self.root
            ));
        }
        let _one_at_a_time = self.updating.lock().await;
        self.index.prepare(false).await.map_err(explain)?;
        self.index.sync(root).await.map_err(explain)?;
        Ok(())
    }
}

fn check(field: &str, value: Option<&str>, allowed: &[&str]) -> Result<(), String> {
    match value {
        Some(value) if !allowed.contains(&value) => Err(format!(
            "`{value}` is not a {field}. Use one of: {}.",
            allowed.join(", ")
        )),
        _ => Ok(()),
    }
}

#[expect(clippy::needless_pass_by_value, reason = "used with map_err")]
fn explain(error: Error) -> String {
    let text = error.explain();
    if matches!(error, Error::Client(_)) {
        format!("{text}\nOpenSearch is probably not running. Use grep instead, and tell the user.")
    } else {
        text
    }
}

/// Short on purpose: every line costs the agent tokens, and it can open the file.
fn describe(results: &Results, root: Option<&str>) -> String {
    if results.hits.is_empty() {
        return match root {
            Some(root) => format!("No results in {root}. Try fewer or other words."),
            None => "No results. Try fewer or other words.".to_owned(),
        };
    }
    let mut text = format!("Best {} of {}:\n", results.hits.len(), results.total);
    for hit in &results.hits {
        let source = &hit.source;
        let container = source.container.as_deref().map(|name| format!("{name}."));
        // Writing to a String cannot fail.
        let _ = write!(
            text,
            "\n{}:{} ({} {}{}, lines {}-{})\n  {}\n",
            source.path,
            hit.line,
            source.kind,
            container.unwrap_or_default(),
            source.name,
            source.start_line,
            source.end_line,
            printable(hit.snippet(), false)
        );
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_kind_is_explained() {
        assert!(check("kind", None, &KINDS).is_ok());
        assert!(check("kind", Some("function"), &KINDS).is_ok());
        let message = check("kind", Some("method"), &KINDS).unwrap_err();
        assert!(message.contains("`method`") && message.contains("function"));
    }
}
