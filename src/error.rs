use std::{error::Error as _, io, path::PathBuf};

use opensearch::http::response::Response;
use serde_json::Value;

/// Errors this program reports to the user.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("{}: {source}", path.display())]
    File { path: PathBuf, source: io::Error },
    #[error("{}: {source}", path.display())]
    EvalFile {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("tree-sitter grammar does not load")]
    Grammar(#[from] tree_sitter::LanguageError),
    #[error("cannot talk to OpenSearch")]
    Client(#[from] opensearch::Error),
    #[error("OpenSearch answered {status}: {reason}")]
    Response { status: u16, reason: String },
    #[error("OpenSearch rejected {document}: {reason}")]
    Document { document: String, reason: String },
    #[error("OpenSearch is overloaded: it kept answering 429")]
    Overloaded,
    #[error("the index was built with other settings or mappings; run `index` with --recreate")]
    Outdated,
    #[error("index `{0}` was not created by codescout, so it is left alone")]
    Foreign(String),
    #[error("the search model does not start: {0}")]
    Model(String),
    #[error("cannot serve on port {port}: {source}")]
    Serve { port: u16, source: io::Error },
    #[error("the MCP connection failed: {0}")]
    Mcp(String),
    #[error("MRR {actual:.3} is below the required {required:.3}")]
    Quality { actual: f64, required: f64 },
}

impl Error {
    /// The message, followed by what caused it.
    pub(crate) fn explain(&self) -> String {
        let mut text = self.to_string();
        let mut source = self.source();
        while let Some(cause) = source {
            text = format!("{text}: {cause}");
            source = cause.source();
        }
        text
    }
}

/// Reads the body, and turns an error status into an `Error` with its reason.
///
/// The client returns `Ok` for a 404 or 500: only a failed connection is an
/// `Err`. Without this check a failed search looks like an empty one.
pub(crate) async fn json(response: Response) -> Result<Value, Error> {
    let status = response.status_code();
    if status.is_success() {
        return Ok(response.json().await?);
    }
    let text = response.text().await?;
    let reason = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|body| Some(body["error"]["reason"].as_str()?.to_owned()))
        .unwrap_or(text);
    Err(Error::Response {
        status: status.as_u16(),
        reason,
    })
}
