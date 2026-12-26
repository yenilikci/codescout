//! The web interface: a JSON API and the files built from `ui/`.

use std::{net::Ipv4Addr, path::Path, sync::Arc};

use axum::{
    Json, Router,
    extract::{Query as Params, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use serde_json::json;
use tower_http::services::ServeDir;

use crate::{
    error::Error,
    index::Index,
    search::{Query, Results},
};

const LIMIT: usize = 50;

#[derive(Debug, Deserialize)]
struct SearchParams {
    q: String,
    kind: Option<String>,
    language: Option<String>,
}

/// Runs until the program is stopped.
pub(crate) async fn run(index: Index, port: u16, ui: &Path) -> Result<(), Error> {
    if !ui.join("index.html").exists() {
        eprintln!(
            "{} has no interface yet; build it with: npm --prefix ui ci && npm --prefix ui run build",
            ui.display()
        );
    }
    let serve_error = |source| Error::Serve { port, source };
    // Only this computer: the index holds the source code of private projects.
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .map_err(serve_error)?;
    println!("http://localhost:{port}");
    axum::serve(listener, router(index, ui))
        .await
        .map_err(serve_error)
}

fn router(index: Index, ui: &Path) -> Router {
    Router::new()
        .route("/api/search", get(search))
        .with_state(Arc::new(index))
        .fallback_service(ServeDir::new(ui))
        .layer(middleware::from_fn(only_local_hosts))
}

async fn search(
    State(index): State<Arc<Index>>,
    Params(params): Params<SearchParams>,
) -> Result<Json<Results>, Error> {
    let query = Query {
        text: params.q,
        kind: params.kind,
        language: params.language,
        path: None,
        limit: LIMIT,
    };
    Ok(Json(index.search(&query).await?))
}

/// Refuses requests that reached this server under another host name.
///
/// Without this, a website could point its own domain at 127.0.0.1 and read
/// the answers from a visitor's browser (DNS rebinding).
async fn only_local_hosts(request: Request, next: Next) -> Response {
    if is_local(request.headers()) {
        next.run(request).await
    } else {
        StatusCode::FORBIDDEN.into_response()
    }
}

fn is_local(headers: &HeaderMap) -> bool {
    let host = headers
        .get(header::HOST)
        .and_then(|host| host.to_str().ok());
    let name = host.map(|host| host.rsplit_once(':').map_or(host, |(name, _port)| name));
    matches!(name, Some("localhost" | "127.0.0.1"))
}

/// Problem Details (RFC 9457) with a `code`, as the UI's client expects.
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let (status, code) = match &self {
            Error::Client(_) => (StatusCode::SERVICE_UNAVAILABLE, "OPENSEARCH_UNREACHABLE"),
            Error::Response { status: 404, .. } => (StatusCode::NOT_FOUND, "INDEX_NOT_FOUND"),
            _ => (StatusCode::INTERNAL_SERVER_ERROR, "SEARCH_FAILED"),
        };
        let problem = json!({
            "type": "about:blank",
            "title": status.canonical_reason(),
            "status": status.as_u16(),
            "code": code,
            "detail": self.explain(),
        });
        let content_type = [(header::CONTENT_TYPE, "application/problem+json")];
        (status, content_type, problem.to_string()).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_host_names_are_answered() {
        let local = |host: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::HOST, host.parse().unwrap());
            is_local(&headers)
        };
        assert!(local("localhost:7700"));
        assert!(local("127.0.0.1"));
        assert!(!local("evil.example:7700"));
        assert!(!local("localhost.evil.example"));
        assert!(!is_local(&HeaderMap::new()));
    }
}
