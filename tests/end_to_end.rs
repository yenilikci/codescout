//! Runs the program against a real OpenSearch.
//!
//! `docker compose up -d --wait`, then `cargo test -- --ignored`.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use opensearch::{
    DeleteByQueryParts, OpenSearch,
    http::transport::Transport,
    indices::{IndicesCreateParts, IndicesDeleteParts},
};
use serde_json::json;

fn url() -> String {
    std::env::var("OPENSEARCH_URL").unwrap_or_else(|_| "http://localhost:9200".to_owned())
}

fn codescout(index: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_codescout"))
        .args(["--url", &url(), "--index", index])
        .args(args)
        .output()
        .unwrap()
}

fn succeed(index: &str, args: &[&str]) -> String {
    let output = codescout(index, args);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{args:?} failed: {errors}");
    String::from_utf8(output.stdout).unwrap()
}

fn client() -> OpenSearch {
    OpenSearch::new(Transport::single_node(&url()).unwrap())
}

async fn delete_index(name: &str) {
    let client = client();
    let indices = client.indices();
    indices
        .delete(IndicesDeleteParts::Index(&[name]))
        .ignore_unavailable(true)
        .send()
        .await
        .unwrap()
        .error_for_status_code()
        .unwrap();
}

/// A fresh directory with two source files.
fn project(name: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let client = "struct HttpClient;\n\nimpl HttpClient {\n    /// Tries again after a failure.\n    fn send_with_retry(&self) {\n        self.wait_for_backoff();\n    }\n}\n";
    fs::write(root.join("client.rs"), client).unwrap();
    fs::write(
        root.join("queue.ts"),
        "export class JobQueue {\n  push() {}\n}\nregister(\"nightly\");\n",
    )
    .unwrap();
    root
}

#[tokio::test]
#[ignore = "needs OpenSearch"]
async fn index_follows_the_files() {
    let index = "codescout-test-sync";
    delete_index(index).await;
    let root = project("sync");
    let dir = root.to_str().unwrap();

    let first = succeed(index, &["index", dir]);
    assert!(
        first.contains("2 indexed, 0 unchanged, 0 removed"),
        "{first}"
    );
    let second = succeed(index, &["index", dir]);
    assert!(
        second.contains("0 indexed, 2 unchanged, 0 removed"),
        "{second}"
    );

    // A name written another way, a comment, and the exact line in the file.
    let found = succeed(index, &["search", "sendWithRetry"]);
    assert!(
        found.contains("function HttpClient.send_with_retry"),
        "{found}"
    );
    let found = succeed(index, &["search", "after", "a", "failure"]);
    assert!(found.contains("send_with_retry"), "{found}");
    let found = succeed(index, &["search", "backoff"]);
    assert!(found.contains("client.rs:6"), "{found}");

    // Leftover code keeps its line, though what came before it was cut out.
    let found = succeed(index, &["search", "nightly"]);
    assert!(found.contains("queue.ts:4"), "{found}");

    let found = succeed(index, &["search", "push", "--lang", "rust"]);
    assert_eq!(found, "");
    let queue = root.join("queue.ts");
    let found = succeed(
        index,
        &["search", "push", "--path", queue.to_str().unwrap()],
    );
    assert!(found.contains("function JobQueue.push"), "{found}");

    fs::write(&queue, "export class JobQueue {\n  enqueue() {}\n}\n").unwrap();
    fs::remove_file(root.join("client.rs")).unwrap();
    let changed = succeed(index, &["index", dir]);
    assert!(
        changed.contains("1 indexed, 0 unchanged, 2 removed"),
        "{changed}"
    );
    assert_eq!(succeed(index, &["search", "push"]), "");
    assert_eq!(succeed(index, &["search", "send_with_retry"]), "");
    assert!(succeed(index, &["search", "enqueue"]).contains("JobQueue.enqueue"));

    delete_index(index).await;
}

#[tokio::test]
#[ignore = "needs OpenSearch"]
async fn a_half_indexed_file_is_repaired() {
    let index = "codescout-test-repair";
    delete_index(index).await;
    let root = project("repair");
    let dir = root.to_str().unwrap();
    succeed(index, &["index", dir]);

    // The state a crash in the middle of an upload leaves behind.
    client()
        .delete_by_query(DeleteByQueryParts::Index(&[index]))
        .refresh(true)
        .body(json!({ "query": { "term": { "name.exact": "send_with_retry" } } }))
        .send()
        .await
        .unwrap()
        .error_for_status_code()
        .unwrap();
    assert_eq!(succeed(index, &["search", "backoff"]), "");

    let repaired = succeed(index, &["index", dir]);
    assert!(
        repaired.contains("1 indexed, 1 unchanged, 0 removed"),
        "{repaired}"
    );
    assert!(succeed(index, &["search", "backoff"]).contains("send_with_retry"));

    delete_index(index).await;
}

#[tokio::test]
#[ignore = "needs OpenSearch"]
async fn another_programs_index_is_never_deleted() {
    let index = "codescout-test-foreign";
    delete_index(index).await;
    let client = client();
    client
        .indices()
        .create(IndicesCreateParts::Index(index))
        .send()
        .await
        .unwrap()
        .error_for_status_code()
        .unwrap();

    let root = project("foreign");
    let output = codescout(index, &["index", "--recreate", root.to_str().unwrap()]);
    let errors = String::from_utf8(output.stderr).unwrap();
    assert!(!output.status.success());
    assert!(errors.contains("was not created by codescout"), "{errors}");

    delete_index(index).await;
}
