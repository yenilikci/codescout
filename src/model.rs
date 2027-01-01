//! Puts the model that finds code by meaning into OpenSearch.
//!
//! The model runs inside OpenSearch: no code leaves the computer. OpenSearch
//! downloads it once, about 90 MB, from artifacts.opensearch.org.

use std::time::Duration;

use opensearch::{
    OpenSearch,
    http::{Method, headers::HeaderMap, request::JsonBody},
};
use serde_json::{Value, json};

use crate::error::{Error, json as read_json};

/// Trained to match questions with the texts that answer them.
const NAME: &str = "huggingface/sentence-transformers/multi-qa-MiniLM-L6-cos-v1";
const VERSION: &str = "1.0.2";
const POLL: Duration = Duration::from_secs(1);
/// Long enough to download the model over a slow connection.
const POLLS: u32 = 600;

/// The id of the model in this OpenSearch, which is installed and loaded if needed.
pub(crate) async fn install(client: &OpenSearch) -> Result<String, Error> {
    let search = json!({ "query": { "bool": {
        "filter": { "term": { "name.keyword": NAME } },
        // The parts of the model file are stored as documents too.
        "must_not": { "exists": { "field": "chunk_number" } }
    } } });
    let found = send(
        client,
        Method::Post,
        "/_plugins/_ml/models/_search",
        Some(search),
    )
    .await;
    let found = match found {
        // Nobody has installed a model here yet.
        Err(Error::Response { status: 404, .. }) => Value::Null,
        found => found?,
    };
    let model = &found["hits"]["hits"][0];
    let started = if let Some(id) = model["_id"].as_str() {
        if is_loaded(client, id).await? {
            return Ok(id.to_owned());
        }
        let path = format!("/_plugins/_ml/models/{id}/_deploy");
        send(client, Method::Post, &path, None).await?
    } else {
        eprintln!("OpenSearch downloads the search model once, about 90 MB");
        let model = json!({ "name": NAME, "version": VERSION, "model_format": "TORCH_SCRIPT" });
        let path = "/_plugins/_ml/models/_register?deploy=true";
        send(client, Method::Post, path, Some(model)).await?
    };

    let task = started["task_id"].as_str().unwrap_or_default();
    let path = format!("/_plugins/_ml/tasks/{task}");
    for _ in 0..POLLS {
        let mut task = send(client, Method::Get, &path, None).await?;
        match task["state"].as_str() {
            Some("COMPLETED") => {
                if let Value::String(id) = task["model_id"].take() {
                    return Ok(id);
                }
                return Err(Error::Model("the finished task names no model".to_owned()));
            }
            Some("FAILED" | "COMPLETED_WITH_ERROR") => {
                let error = task["error"].to_string();
                // OpenSearch can report a load that still runs as failed, so
                // that we ask for a second one. Wait for the first.
                let Some(id) = task["model_id"]
                    .as_str()
                    .filter(|_| error.contains("Duplicate deploy model task"))
                else {
                    return Err(Error::Model(error));
                };
                if is_loaded(client, id).await? {
                    return Ok(id.to_owned());
                }
                tokio::time::sleep(POLL).await;
            }
            _ => tokio::time::sleep(POLL).await,
        }
    }
    Err(Error::Model("it is still not ready".to_owned()))
}

/// Whether the model is ready, after waiting for a load that has begun.
///
/// After a start, OpenSearch loads the model itself. A second request at that
/// moment fails and marks the model as broken, and then OpenSearch does not
/// load it after the next start either.
async fn is_loaded(client: &OpenSearch, id: &str) -> Result<bool, Error> {
    let path = format!("/_plugins/_ml/models/{id}");
    for _ in 0..POLLS {
        let model = send(client, Method::Get, &path, None).await?;
        match model["model_state"].as_str() {
            Some("DEPLOYING") => tokio::time::sleep(POLL).await,
            state => return Ok(state == Some("DEPLOYED")),
        }
    }
    Err(Error::Model("it is still not ready".to_owned()))
}

/// The client has no functions for the model plugin.
async fn send(
    client: &OpenSearch,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> Result<Value, Error> {
    let body = body.map(JsonBody::new);
    let response = client
        .send(method, path, HeaderMap::new(), None::<&()>, body, None)
        .await?;
    read_json(response).await
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use axum::{Json, Router, routing};
    use opensearch::http::transport::Transport;

    use super::*;

    /// A second request to load the model would break it. This server has no
    /// route for one, so `install` would fail.
    #[tokio::test]
    async fn a_model_that_is_loading_is_only_waited_for() {
        static POLLED: AtomicU32 = AtomicU32::new(0);
        let found = json!({ "hits": { "hits": [{ "_id": "m" }] } });
        let state = || async {
            let first = POLLED.fetch_add(1, Ordering::Relaxed) == 0;
            Json(json!({ "model_state": if first { "DEPLOYING" } else { "DEPLOYED" } }))
        };
        let opensearch = Router::new()
            .route(
                "/_plugins/_ml/models/_search",
                routing::post(async || Json(found)),
            )
            .route("/_plugins/_ml/models/m", routing::get(state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async { axum::serve(listener, opensearch).await });

        let client = OpenSearch::new(Transport::single_node(&url).unwrap());
        assert_eq!(install(&client).await.unwrap(), "m");
        assert_eq!(POLLED.load(Ordering::Relaxed), 2);
    }

    /// OpenSearch marks a slow load as failed for a moment. The second load
    /// that follows is refused, but the first one still finishes.
    #[tokio::test]
    async fn a_refused_second_load_waits_for_the_first() {
        static POLLED: AtomicU32 = AtomicU32::new(0);
        let found = json!({ "hits": { "hits": [{ "_id": "m" }] } });
        let state = || async {
            let polled = POLLED.fetch_add(1, Ordering::Relaxed);
            let state = ["DEPLOY_FAILED", "DEPLOY_FAILED", "DEPLOYING"].get(polled as usize);
            Json(json!({ "model_state": state.unwrap_or(&"DEPLOYED") }))
        };
        let refused = json!({
            "model_id": "m",
            "state": "FAILED",
            "error": r#"{"node":"Duplicate deploy model task"}"#,
        });
        let opensearch = Router::new()
            .route(
                "/_plugins/_ml/models/_search",
                routing::post(async || Json(found)),
            )
            .route("/_plugins/_ml/models/m", routing::get(state))
            .route(
                "/_plugins/_ml/models/m/_deploy",
                routing::post(async || Json(json!({ "task_id": "t" }))),
            )
            .route(
                "/_plugins/_ml/tasks/t",
                routing::get(async || Json(refused)),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async { axum::serve(listener, opensearch).await });

        let client = OpenSearch::new(Transport::single_node(&url).unwrap());
        assert_eq!(install(&client).await.unwrap(), "m");
        assert_eq!(POLLED.load(Ordering::Relaxed), 4);
    }
}
