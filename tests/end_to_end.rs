//! Runs the program against a real OpenSearch.
//!
//! `docker compose up -d --wait`, then `cargo test -- --ignored`.

use std::{
    fs,
    io::{BufRead, BufReader, Lines, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Output, Stdio},
};

use opensearch::{
    DeleteByQueryParts, OpenSearch,
    http::transport::Transport,
    indices::{IndicesCreateParts, IndicesDeleteParts},
};
use serde_json::{Value, json};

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
async fn finds_code_by_meaning() {
    let index = "codescout-test-meaning";
    delete_index(index).await;
    let root = project("meaning");
    succeed(index, &["index", root.to_str().unwrap()]);

    // No word of the question is in the code, its comment or its path.
    let found = succeed(index, &["search", "repeat when something went wrong"]);
    let first = found.lines().nth(1).unwrap_or_default();
    assert!(first.contains("HttpClient.send_with_retry"), "{found}");

    // The filter also applies to what the model finds.
    let filter = ["--path", root.to_str().unwrap(), "--lang", "typescript"];
    let found = succeed(
        index,
        &[&["search", "repeat when it went wrong"], &filter[..]].concat(),
    );
    assert!(
        found.contains("queue.ts") && !found.contains("client.rs"),
        "{found}"
    );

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

/// A coding agent's side of the MCP connection.
struct Agent {
    process: Child,
    answers: Lines<BufReader<ChildStdout>>,
    last_id: u32,
}

impl Agent {
    fn connect(index: &str, root: &Path) -> Self {
        Self::connect_to(&url(), index, root)
    }

    fn connect_to(url: &str, index: &str, root: &Path) -> Self {
        let mut process = Command::new(env!("CARGO_BIN_EXE_codescout"))
            .args(["--url", url, "--index", index, "mcp"])
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let answers = BufReader::new(process.stdout.take().unwrap()).lines();
        let mut agent = Self {
            process,
            answers,
            last_id: 0,
        };
        agent.send(
            &json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": { "name": "test", "version": "1" }
        } }),
        );
        assert_eq!(agent.receive()["result"]["serverInfo"]["name"], "codescout");
        agent.send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        agent
    }

    fn send(&mut self, message: &Value) {
        writeln!(self.process.stdin.as_mut().unwrap(), "{message}").unwrap();
    }

    fn receive(&mut self) -> Value {
        serde_json::from_str(&self.answers.next().unwrap().unwrap()).unwrap()
    }

    /// Every request needs its own id, or the server ignores it.
    fn request(&mut self, method: &str, params: &Value) {
        self.last_id += 1;
        let id = self.last_id;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
    }

    fn call(&mut self, arguments: &Value) {
        let params = json!({ "name": "search", "arguments": arguments });
        self.request("tools/call", &params);
    }

    /// The text of the next answer, and whether it is an error.
    fn text(&mut self) -> (String, bool) {
        let answer = self.receive();
        let result = &answer["result"];
        let text = result["content"][0]["text"].as_str();
        let text = text.unwrap_or_else(|| panic!("{answer}")).to_owned();
        (text, result["isError"] == true)
    }

    fn search(&mut self, arguments: &Value) -> (String, bool) {
        self.call(arguments);
        self.text()
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        // Without its input, the server must stop by itself.
        drop(self.process.stdin.take());
        let _ = self.process.wait();
    }
}

#[tokio::test]
#[ignore = "needs OpenSearch"]
async fn an_agent_searches_its_own_project() {
    let index = "codescout-test-mcp";
    delete_index(index).await;
    let root = project("mcp");
    let other = project("mcp-other");
    succeed(index, &["index", other.to_str().unwrap()]);
    fs::remove_file(root.join("queue.ts")).unwrap();
    let mut agent = Agent::connect(index, &root);

    agent.request("tools/list", &json!({}));
    let tools = agent.receive();
    let tool = &tools["result"]["tools"][0];
    assert_eq!(tool["name"], "search");
    assert_eq!(tool["inputSchema"]["required"], json!(["query"]));

    // Never indexed by hand: the first search does it.
    let (found, failed) = agent.search(&json!({ "query": "sendWithRetry" }));
    assert!(
        !failed && found.contains("client.rs:5 (function HttpClient.send_with_retry, lines 5-7)"),
        "{found}"
    );

    // Another project shows up only when asked for.
    let (found, _) = agent.search(&json!({ "query": "push" }));
    assert!(found.starts_with("No results in "), "{found}");
    let (found, _) = agent.search(&json!({ "query": "push", "everywhere": true }));
    assert!(found.contains("JobQueue.push"), "{found}");

    // The agent edits a file, then sends two searches at once.
    fs::write(root.join("client.rs"), "fn cancel_order() {}\n").unwrap();
    agent.call(&json!({ "query": "cancelOrder" }));
    agent.call(&json!({ "query": "cancelOrder" }));
    for _ in 0..2 {
        let (found, failed) = agent.text();
        assert!(
            !failed && found.contains("function cancel_order"),
            "{found}"
        );
    }

    let (message, failed) = agent.search(&json!({ "query": "x", "kind": "method" }));
    assert!(failed && message.contains("Use one of"), "{message}");

    drop(agent);
    delete_index(index).await;
}

#[test]
fn an_agent_is_told_when_opensearch_is_down() {
    let root = project("mcp-down");
    // Port 9 is reserved, and nothing listens there.
    let mut agent = Agent::connect_to("http://127.0.0.1:9", "codescout", &root);
    let (message, failed) = agent.search(&json!({ "query": "x" }));
    assert!(failed && message.contains("Use grep instead"), "{message}");
}
