//! Turns a question into an OpenSearch query and hits into file locations.

use std::collections::HashSet;

use opensearch::SearchParts;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    error::{Error, json as read_json},
    index::{Index, under},
};

/// Mark matches in highlighted code. Private-use characters do not occur in
/// normal source text, and the highlighter does not trim them.
pub(crate) const MATCH_START: char = '\u{e000}';
pub(crate) const MATCH_END: char = '\u{e001}';

/// Shorter questions are names, which the words alone find better and faster.
const MIN_WORDS_FOR_MEANING: usize = 3;
/// How many results the words and the meaning each contribute.
const CANDIDATES: usize = 100;

#[derive(Debug, Default)]
pub(crate) struct Query {
    pub(crate) text: String,
    pub(crate) language: Option<String>,
    pub(crate) kind: Option<String>,
    /// Absolute path of a file or directory to search in.
    pub(crate) path: Option<String>,
    pub(crate) limit: usize,
}

#[derive(Debug, JsonSchema, Serialize)]
pub(crate) struct Results {
    pub(crate) total: u64,
    pub(crate) hits: Vec<Hit>,
    pub(crate) kinds: Vec<Count>,
    pub(crate) languages: Vec<Count>,
}

/// How many results have a value, such as the kind `function`.
#[derive(Debug, JsonSchema, Serialize)]
pub(crate) struct Count {
    value: String,
    count: u64,
}

#[derive(Debug, JsonSchema, Serialize)]
pub(crate) struct Hit {
    pub(crate) id: String,
    pub(crate) score: f64,
    #[serde(flatten)]
    pub(crate) source: Source,
    /// The line of the file that matches best.
    pub(crate) line: usize,
}

#[derive(Debug, Deserialize, JsonSchema, Serialize)]
pub(crate) struct Source {
    pub(crate) path: String,
    pub(crate) language: String,
    pub(crate) kind: String,
    pub(crate) name: String,
    pub(crate) container: Option<String>,
    pub(crate) start_line: usize,
    pub(crate) end_line: usize,
    /// With the matches between `MATCH_START` and `MATCH_END`.
    pub(crate) code: String,
}

impl Index {
    pub(crate) async fn search(&self, query: &Query) -> Result<Results, Error> {
        let index = [self.name.as_str()];
        let search = self.client.search(SearchParts::Index(&index));
        let by_meaning = query.text.split_whitespace().count() >= MIN_WORDS_FOR_MEANING;
        let response = read_json(search.body(query.body(by_meaning)).send().await?).await;
        let mut response = match response {
            // The model loads for a while after OpenSearch starts. Until then,
            // results from the words alone are better than none.
            Err(Error::Response { reason, .. }) if by_meaning => {
                eprintln!("searched without the model: {reason}");
                let search = self.client.search(SearchParts::Index(&index));
                read_json(search.body(query.body(false)).send().await?).await?
            }
            response => response?,
        };
        let hits = match response["hits"]["hits"].take() {
            Value::Array(hits) => hits,
            _ => Vec::new(),
        };
        Ok(Results {
            total: response["hits"]["total"]["value"]
                .as_u64()
                .unwrap_or_default(),
            hits: hits
                .into_iter()
                .map(Hit::from_json)
                .collect::<Result<_, _>>()?,
            kinds: counts(&response["aggregations"]["kinds"]),
            languages: counts(&response["aggregations"]["languages"]),
        })
    }
}

impl Query {
    fn body(&self, by_meaning: bool) -> Value {
        // Filters do not change the score, and OpenSearch can cache them.
        let mut filters = Vec::new();
        if let Some(path) = &self.path {
            filters.push(under(path));
        }
        // These run after the counts below, so that choosing "function" does
        // not make the count of every other kind drop to zero.
        let mut choices = Vec::new();
        if let Some(language) = &self.language {
            choices.push(json!({ "term": { "language": language } }));
        }
        if let Some(kind) = &self.kind {
            choices.push(json!({ "term": { "kind": kind } }));
        }
        let text = self.text.trim();
        let mut query = json!({ "boosting": {
            "positive": { "bool": {
                "filter": &filters,
                "must": { "dis_max": { "queries": [
                    { "multi_match": {
                        "query": text,
                        "type": "cross_fields",
                        "fields": ["name^2", "container^2", "doc^2", "path.words", "code"],
                        "tie_breaker": 0.3,
                        "minimum_should_match": "2<60%"
                    } },
                    // The last word may be half typed.
                    { "match_bool_prefix": {
                        "name": { "query": text, "operator": "and" }
                    } }
                ] } },
                "should": [
                    { "term": { "name.exact": { "value": text, "boost": 10 } } }
                ]
            } },
            // Leftover code is a worse answer than a declaration.
            "negative": { "term": { "kind": "module" } },
            "negative_boost": 0.5
        } });
        if by_meaning {
            let meaning = json!({ "query_text": text, "k": CANDIDATES, "filter": { "bool": { "filter": filters } } });
            query = json!({ "hybrid": {
                "queries": [query, { "neural": { "about": meaning } }],
                "weights": [0.5, 0.5],
                // The two scores have different scales. `min_max` moves both to
                // 0..1 before they are added.
                "fusion": {
                    "window_size": CANDIDATES,
                    "normalization": { "technique": "min_max" },
                    "combination": { "technique": "arithmetic_mean" }
                }
            } });
        }
        json!({
            "size": self.limit,
            "track_total_hits": true,
            "_source": ["path", "language", "kind", "name", "container", "start_line", "end_line", "code"],
            "query": query,
            "post_filter": { "bool": { "filter": choices } },
            "aggs": {
                "kinds": { "terms": { "field": "kind", "size": 20 } },
                "languages": { "terms": { "field": "language" } }
            },
            "highlight": {
                "pre_tags": [MATCH_START],
                "post_tags": [MATCH_END],
                // 0 returns the whole field, so the line number can be counted.
                "fields": { "code": { "number_of_fragments": 0 } }
            }
        })
    }
}

impl Hit {
    fn from_json(mut hit: Value) -> Result<Self, Error> {
        let mut source: Source =
            serde_json::from_value(hit["_source"].take()).map_err(opensearch::Error::from)?;
        // Absent when only the name, comment or path matched.
        if let Some(code) = hit["highlight"]["code"][0].as_str() {
            // The highlighter trims the text. Without the line breaks it cut
            // from the start, every line number would be too low.
            let rest = source.code.trim_start_matches(|c| c <= ' ').len();
            source.code.truncate(source.code.len() - rest);
            source.code.push_str(code);
        }
        Ok(Self {
            id: hit["_id"].as_str().unwrap_or_default().to_owned(),
            score: hit["_score"].as_f64().unwrap_or_default(),
            line: source.start_line + best_line(&source.code).0,
            source,
        })
    }

    /// The best line, with the matches between `MATCH_START` and `MATCH_END`.
    pub(crate) fn snippet(&self) -> &str {
        best_line(&self.source.code).1
    }
}

fn counts(aggregation: &Value) -> Vec<Count> {
    let buckets = aggregation["buckets"].as_array().into_iter().flatten();
    buckets
        .filter_map(|bucket| {
            Some(Count {
                value: bucket["key"].as_str()?.to_owned(),
                count: bucket["doc_count"].as_u64()?,
            })
        })
        .collect()
}

/// The first line with the most different matches: `parseDate(): Date` says
/// more than `date = date + date`. The declaration, if nothing matches.
fn best_line(code: &str) -> (usize, &str) {
    let mut best = (0, "", 0);
    for (n, line) in code.lines().enumerate() {
        let matches: HashSet<String> = line
            .split(MATCH_START)
            .skip(1)
            .filter_map(|rest| Some(rest.split_once(MATCH_END)?.0.to_lowercase()))
            .collect();
        if n == 0 || matches.len() > best.2 {
            best = (n, line, matches.len());
        }
    }
    (best.0, best.1.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_line_with_the_most_different_matches() {
        let code = "fn a() {\n  \u{e000}b\u{e001} \u{e000}B\u{e001};\n  \u{e000}b\u{e001} \u{e000}c\u{e001};\n}";
        assert_eq!(best_line(code), (2, "\u{e000}b\u{e001} \u{e000}c\u{e001};"));
        assert_eq!(best_line("fn a() {\n}"), (0, "fn a() {"));
        assert_eq!(best_line(""), (0, ""));
    }
}
