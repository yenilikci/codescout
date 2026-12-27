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

/// The id of the model in this OpenSearch, which is installed if needed.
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
        if model["_source"]["model_state"] == "DEPLOYED" {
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
                return Err(Error::Model(task["error"].to_string()));
            }
            _ => tokio::time::sleep(POLL).await,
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
