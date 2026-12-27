//! Keeps the OpenSearch index in step with the files on disk.

use std::{collections::HashMap, fs, path::Path, time::Duration};

use ignore::WalkBuilder;
use opensearch::{
    BulkOperation, BulkParts, DeleteByQueryParts, OpenSearch, SearchParts,
    http::{StatusCode, transport::Transport},
    indices::{
        IndicesCreateParts, IndicesDeleteParts, IndicesGetMappingParts, IndicesRefreshParts,
    },
    params::Conflicts,
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    chunk::{self, Chunk, Grammar},
    error::{Error, json as read_json},
    model,
};

const DEFINITION: &str = include_str!("index.json");
/// Larger files are generated or minified more often than written by hand.
const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// The model needs about ten seconds for this much. If the run is stopped, the
/// next one continues after the last batch.
const BATCH_BYTES: usize = 512 * 1024;
const BULK_ATTEMPTS: u32 = 6;
const MODEL_ATTEMPTS: u32 = 60;
/// The model reads only the start of a text, about 128 words.
const ABOUT_CHARS: usize = 1500;

#[derive(Debug)]
pub(crate) struct Index {
    pub(crate) client: OpenSearch,
    pub(crate) name: String,
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Summary {
    pub(crate) indexed: usize,
    pub(crate) unchanged: usize,
    pub(crate) removed: usize,
}

#[derive(Debug, Serialize)]
struct Document {
    #[serde(skip)]
    id: String,
    path: String,
    language: &'static str,
    kind: &'static str,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    container: Option<String>,
    doc: String,
    code: String,
    /// What the model reads to find this by meaning.
    about: String,
    start_line: usize,
    end_line: usize,
    /// Identifies this content at this path. See `revision`.
    revision: String,
    /// How many documents the file has, to notice a half-indexed file.
    file_chunks: usize,
}

impl Index {
    pub(crate) fn connect(url: &str, name: String) -> Result<Self, Error> {
        Ok(Self {
            client: OpenSearch::new(Transport::single_node(url)?),
            name,
        })
    }

    /// Creates the index, or checks that the existing one has our mappings.
    pub(crate) async fn prepare(&self, recreate: bool) -> Result<(), Error> {
        let fingerprint = blake3::hash(DEFINITION.as_bytes()).to_hex().to_string();
        let indices = self.client.indices();
        let index = [self.name.as_str()];

        let response = indices
            .get_mapping(IndicesGetMappingParts::Index(&index))
            .send()
            .await?;
        if response.status_code() != StatusCode::NOT_FOUND {
            let body = read_json(response).await?;
            let existing = body[&self.name]["mappings"]["_meta"]["codescout"].as_str();
            match existing {
                None => return Err(Error::Foreign(self.name.clone())),
                Some(_) if recreate => {
                    let delete = indices.delete(IndicesDeleteParts::Index(&index));
                    read_json(delete.send().await?).await?;
                }
                Some(existing) if existing == fingerprint => return Ok(()),
                Some(_) => return Err(Error::Outdated),
            }
        }

        let mut definition: Value =
            serde_json::from_str(DEFINITION).map_err(opensearch::Error::from)?;
        definition["mappings"]["_meta"] = json!({ "codescout": fingerprint });
        definition["mappings"]["properties"]["about"]["model_id"] =
            model::install(&self.client).await?.into();
        let create = indices.create(IndicesCreateParts::Index(&self.name));
        read_json(create.body(definition).send().await?).await?;
        Ok(())
    }

    /// Indexes new and changed files under `root` and removes deleted ones.
    pub(crate) async fn sync(&self, root: &Path) -> Result<Summary, Error> {
        let root = absolute(root)?;
        let mut known = self.revisions(&root).await?;
        let mut summary = Summary::default();
        let mut batch = Vec::new();
        let mut batch_bytes = 0;

        let files = WalkBuilder::new(&root)
            .require_git(false)
            .max_filesize(Some(MAX_FILE_BYTES))
            .build();
        for entry in files {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    eprintln!("skipped: {error}");
                    continue;
                }
            };
            let Some(grammar) = Grammar::from_path(entry.path()) else {
                continue;
            };
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                continue;
            }
            let (Some(path), Ok(source)) =
                (entry.path().to_str(), fs::read_to_string(entry.path()))
            else {
                eprintln!("skipped: {} is not readable UTF-8", entry.path().display());
                continue;
            };

            let revision = revision(path, &source);
            // `Some(false)` is a file whose upload was cut off: send it again.
            if known.remove(&revision) == Some(true) {
                summary.unchanged += 1;
                continue;
            }
            let stem = entry.path().file_stem().and_then(|stem| stem.to_str());
            let chunks = chunk::split(grammar, stem.unwrap_or_default(), &source)?;
            batch_bytes += source.len();
            batch.extend(documents(path, grammar, &revision, chunks));
            summary.indexed += 1;
            if batch_bytes >= BATCH_BYTES {
                self.upload(&batch).await?;
                eprintln!("{} files indexed so far", summary.indexed);
                batch.clear();
                batch_bytes = 0;
            }
        }
        self.upload(&batch).await?;

        // What is left was not seen on disk. New documents are already in, so a
        // crash before this line leaves duplicates for the next run to remove,
        // never a gap.
        let stale: Vec<_> = known.into_keys().collect();
        summary.removed = stale.len();
        self.remove(&stale).await?;
        self.refresh().await?;
        Ok(summary)
    }

    /// Every file revision under `root`, and whether all its chunks are there.
    async fn revisions(&self, root: &str) -> Result<HashMap<String, bool>, Error> {
        self.refresh().await?;
        let mut revisions = HashMap::new();
        let mut after = Value::Null;
        let index = [self.name.as_str()];
        loop {
            let mut composite = json!({
                "size": 1000,
                "sources": [
                    { "revision": { "terms": { "field": "revision" } } },
                    { "file_chunks": { "terms": { "field": "file_chunks" } } }
                ]
            });
            if !after.is_null() {
                composite["after"] = after;
            }
            let body = json!({
                "size": 0,
                "query": { "bool": { "filter": under(root) } },
                "aggs": { "files": { "composite": composite } }
            });
            let search = self.client.search(SearchParts::Index(&index));
            let mut response = read_json(search.body(body).send().await?).await?;

            let files = &mut response["aggregations"]["files"];
            for bucket in files["buckets"].as_array().into_iter().flatten() {
                if let Some(revision) = bucket["key"]["revision"].as_str() {
                    let complete = bucket["doc_count"] == bucket["key"]["file_chunks"];
                    revisions.insert(revision.to_owned(), complete);
                }
            }
            after = files["after_key"].take();
            if after.is_null() {
                return Ok(revisions);
            }
        }
    }

    /// After OpenSearch starts, its model needs up to a minute to load. Until
    /// then every new document would be refused.
    async fn wait_for_model(&self) -> Result<(), Error> {
        let index = [self.name.as_str()];
        let body =
            json!({ "size": 0, "query": { "neural": { "about": { "query_text": "x", "k": 1 } } } });
        let mut attempt = 0;
        loop {
            let search = self.client.search(SearchParts::Index(&index));
            match read_json(search.body(&body).send().await?).await {
                Err(Error::Response { .. }) if attempt < MODEL_ATTEMPTS => {
                    if attempt == 0 {
                        // OpenSearch does not try again after a failed load.
                        model::install(&self.client).await?;
                    }
                    attempt += 1;
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                result => return result.map(drop),
            }
        }
    }

    /// Sends documents, and sends the ones refused with 429 again.
    async fn upload(&self, documents: &[Document]) -> Result<(), Error> {
        if documents.is_empty() {
            return Ok(());
        }
        self.wait_for_model().await?;
        let mut pending: Vec<&Document> = documents.iter().collect();
        for attempt in 0..BULK_ATTEMPTS {
            if pending.is_empty() {
                return Ok(());
            }
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(250 << attempt)).await;
            }
            let operations: Vec<BulkOperation<&Document>> = pending
                .iter()
                .map(|document| BulkOperation::index(*document).id(&document.id).into())
                .collect();
            let bulk = self.client.bulk(BulkParts::Index(&self.name));
            let response = bulk.body(operations).send().await?;
            if response.status_code() != StatusCode::TOO_MANY_REQUESTS {
                pending = refused(pending, &read_json(response).await?)?;
            }
        }
        if pending.is_empty() {
            Ok(())
        } else {
            Err(Error::Overloaded)
        }
    }

    async fn remove(&self, revisions: &[String]) -> Result<(), Error> {
        // `Proceed`: another run may be removing the same documents. They never
        // change, so a conflict only means that one is already gone.
        // A `terms` query takes at most 65,536 values.
        for revisions in revisions.chunks(10_000) {
            let index = [self.name.as_str()];
            let request = self
                .client
                .delete_by_query(DeleteByQueryParts::Index(&index));
            let body = json!({ "query": { "terms": { "revision": revisions } } });
            read_json(
                request
                    .conflicts(Conflicts::Proceed)
                    .body(body)
                    .send()
                    .await?,
            )
            .await?;
        }
        Ok(())
    }

    /// Makes finished writes visible to searches.
    async fn refresh(&self) -> Result<(), Error> {
        let index = [self.name.as_str()];
        let indices = self.client.indices();
        let request = indices.refresh(IndicesRefreshParts::Index(&index));
        read_json(request.send().await?).await?;
        Ok(())
    }
}

/// The path as stored in the index: absolute, with symbolic links resolved.
pub(crate) fn absolute(path: &Path) -> Result<String, Error> {
    let absolute = fs::canonicalize(path).map_err(|source| Error::File {
        path: path.to_owned(),
        source,
    })?;
    Ok(absolute.to_string_lossy().into_owned())
}

/// Matches a file, or everything inside a directory.
pub(crate) fn under(path: &str) -> Value {
    let separator = std::path::MAIN_SEPARATOR;
    let directory = format!("{}{separator}", path.trim_end_matches(separator));
    json!({ "bool": { "should": [
        { "term": { "path": path } },
        { "prefix": { "path": directory } }
    ] } })
}

/// The path is part of the hash, so equal files in two places differ.
fn revision(path: &str, source: &str) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&chunk::FORMAT.to_le_bytes());
    hasher.update(path.as_bytes());
    hasher.update(&[0]);
    hasher.update(source.as_bytes());
    hasher.finalize().to_hex().to_string()
}

fn documents(
    path: &str,
    grammar: Grammar,
    revision: &str,
    chunks: Vec<Chunk>,
) -> impl Iterator<Item = Document> {
    let file_chunks = chunks.len();
    chunks
        .into_iter()
        .enumerate()
        .map(move |(n, chunk)| Document {
            // The same input gives the same id, so sending twice is harmless.
            id: format!("{revision}-{n}"),
            path: path.to_owned(),
            language: grammar.language(),
            kind: chunk.kind,
            about: about(&chunk),
            name: chunk.name,
            container: chunk.container,
            doc: chunk.doc,
            code: chunk.code,
            start_line: chunk.start_line,
            end_line: chunk.end_line,
            revision: revision.to_owned(),
            file_chunks,
        })
}

/// The name and the comment in plain words. Code says little to a model that
/// was trained on questions and prose, so it is used only without a comment.
fn about(chunk: &Chunk) -> String {
    let container = chunk.container.as_deref().unwrap_or_default();
    let name = plain_words(&format!("{container} {}", chunk.name));
    let doc: Vec<&str> = chunk
        .doc
        .lines()
        .map(|line| line.trim_matches(|c: char| c.is_whitespace() || "/*!".contains(c)))
        .filter(|line| !line.is_empty())
        .collect();
    let text = if doc.is_empty() {
        &chunk.code
    } else {
        &doc.join("\n")
    };
    let text: String = text.chars().take(ABOUT_CHARS).collect();
    format!("{}. {text}", name.trim())
}

/// `sendWithRetry` and `send_with_retry` become `send With Retry` and
/// `send with retry`.
fn plain_words(name: &str) -> String {
    let mut words = String::with_capacity(name.len());
    let mut after_lowercase = false;
    for c in name.chars() {
        if after_lowercase && c.is_uppercase() {
            words.push(' ');
        }
        words.push(if c == '_' { ' ' } else { c });
        after_lowercase = c.is_lowercase() || c.is_numeric();
    }
    words
}

/// A bulk request answers 200 even when some documents failed. Returns those
/// to send again, or an error for one that can never succeed.
fn refused<'a>(sent: Vec<&'a Document>, body: &Value) -> Result<Vec<&'a Document>, Error> {
    if body["errors"] == false {
        return Ok(Vec::new());
    }
    let mut again = Vec::new();
    for (n, document) in sent.into_iter().enumerate() {
        let result = &body["items"][n]["index"];
        match result["status"].as_u64() {
            Some(200..=299) => {}
            Some(429) => again.push(document),
            _ => {
                return Err(Error::Document {
                    document: format!("{}:{}", document.path, document.start_line),
                    reason: result["error"]["reason"].to_string(),
                });
            }
        }
    }
    Ok(again)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn three_documents() -> Vec<Document> {
        let source = "fn a() {}\nfn b() {}\n";
        let chunks = chunk::split(Grammar::Rust, "x", source).unwrap();
        documents("/x.rs", Grammar::Rust, "r", chunks).collect()
    }

    #[test]
    fn only_documents_refused_with_429_are_sent_again() {
        let documents = three_documents();
        let body = json!({ "errors": true, "items": [
            { "index": { "status": 201 } },
            { "index": { "status": 429 } },
            { "index": { "status": 200 } }
        ] });
        let again = refused(documents.iter().collect(), &body).unwrap();
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].id, "r-1");
    }

    #[test]
    fn a_mapping_error_is_not_retried() {
        let documents = three_documents();
        let body = json!({ "errors": true, "items": [
            { "index": { "status": 400, "error": { "reason": "strict" } } }
        ] });
        let result = refused(documents.iter().collect(), &body);
        assert!(matches!(result, Err(Error::Document { .. })));
    }

    #[test]
    fn the_model_reads_names_and_comments_in_plain_words() {
        let source = "/// Tries again.\n///\n/** Twice. */\nfn sendWith_retry() {}\nfn b() {}\n";
        let chunks = chunk::split(Grammar::Rust, "x", source).unwrap();
        assert_eq!(about(&chunks[1]), "send With retry. Tries again.\nTwice.");
        assert_eq!(about(&chunks[2]), "b. fn b() {}");
    }

    #[test]
    fn revision_depends_on_path_and_content() {
        assert_eq!(revision("/a", "x"), revision("/a", "x"));
        assert_ne!(revision("/a", "x"), revision("/b", "x"));
        assert_ne!(revision("/a", "x"), revision("/a", "y"));
    }
}
