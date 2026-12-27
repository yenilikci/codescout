//! The web interface: a JSON API and the files built from `ui/`.

use std::{net::Ipv4Addr, path::Path, sync::Arc};

use axum::{
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use iskele::{App, Json, Problem, Query as Params, Router, get};
use schemars::JsonSchema;
use serde::Deserialize;
use tower_http::services::ServeDir;
use validator::Validate;

use crate::{
    error::Error,
    index::Index,
    search::{Query, Results},
};

const LIMIT: usize = 50;

#[derive(Debug, Deserialize, JsonSchema, Validate)]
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

fn api(index: Index) -> App {
    let routes = Router::new().route("/search", get(search));
    let routes = routes.with_state(Arc::new(index));
    App::new("codescout", env!("CARGO_PKG_VERSION"), routes)
}

fn router(index: Index, ui: &Path) -> axum::Router {
    axum::Router::new()
        .nest("/api", api(index).into_router())
        .fallback_service(ServeDir::new(ui))
        .layer(middleware::from_fn(only_local_hosts))
}

async fn search(
    State(index): State<Arc<Index>>,
    Params(params): Params<SearchParams>,
) -> Result<Json<Results>, SearchError> {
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

/// How a search fails, with the codes that the UI's client expects.
#[derive(Debug, thiserror::Error, Problem)]
enum SearchError {
    #[error("{}", .0.explain())]
    #[problem(status = 503, code = "OPENSEARCH_UNREACHABLE", show_detail)]
    Unreachable(Error),
    #[error("{}", .0.explain())]
    #[problem(status = 404, code = "INDEX_NOT_FOUND")]
    NoIndex(Error),
    #[error("{}", .0.explain())]
    #[problem(status = 500, code = "SEARCH_FAILED", show_detail)]
    Failed(Error),
}

impl From<Error> for SearchError {
    fn from(error: Error) -> Self {
        match error {
            Error::Client(_) => Self::Unreachable(error),
            Error::Response { status: 404, .. } => Self::NoIndex(error),
            _ => Self::Failed(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use iskele::testing::Contract;
    use tower::ServiceExt;

    use super::*;

    /// The document tells the UI's client which errors to expect.
    #[tokio::test]
    async fn the_document_lists_exactly_the_errors_that_happen() {
        let answers = |status| axum::routing::any(async move || (status, "{}"));
        let opensearch = axum::Router::new()
            .route("/none/_search", answers(StatusCode::NOT_FOUND))
            .route("/bad/_search", answers(StatusCode::INTERNAL_SERVER_ERROR));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async { axum::serve(listener, opensearch).await });

        let mut contract = Contract::default();
        // Port 9 is reserved, and nothing listens there.
        for (url, name, uri, status) in [
            (url.as_str(), "none", "/search?q=a", 404),
            (url.as_str(), "bad", "/search?q=a", 500),
            ("http://127.0.0.1:9", "down", "/search?q=a", 503),
            (url.as_str(), "none", "/search", 400),
        ] {
            let index = Index::connect(url, name.to_owned()).unwrap();
            let request = Request::get(uri).body(Body::empty()).unwrap();
            let response = contract.watch(api(index)).oneshot(request).await.unwrap();
            assert_eq!(response.status(), status, "{name} {uri}");
        }
        // The parameters have no rules that could fail.
        contract.skip("GET /search: 422 validation_failed");
        contract.assert_complete();
    }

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
