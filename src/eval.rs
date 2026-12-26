//! Measures search quality against questions with known answers.

use std::{fs, path::Path};

use serde::Deserialize;

use crate::{
    error::Error,
    index::Index,
    search::{Hit, Query},
};

const DEPTH: usize = 10;

#[derive(Debug, Deserialize)]
struct Case {
    query: String,
    /// Right answers, as `path/to/file.rs#name`.
    expect: Vec<String>,
}

/// Prints the rank of the first right answer to each question, and returns the
/// mean reciprocal rank: 1.0 if it always comes first, 0.5 if always second.
pub(crate) async fn run(index: &Index, file: &Path) -> Result<f64, Error> {
    let text = fs::read_to_string(file).map_err(|source| Error::File {
        path: file.to_owned(),
        source,
    })?;
    let cases: Vec<Case> = serde_json::from_str(&text).map_err(|source| Error::EvalFile {
        path: file.to_owned(),
        source,
    })?;

    let mut ranks = Vec::new();
    for case in cases {
        let query = Query {
            text: case.query,
            limit: DEPTH,
            ..Query::default()
        };
        let rank = rank(&index.search(&query).await?.hits, &case.expect);
        match rank {
            Some(rank) => println!("{rank:>4}  {}", query.text),
            None => println!("   -  {}", query.text),
        }
        ranks.push(rank);
    }
    let mrr = mean_reciprocal_rank(&ranks);
    let found = ranks.iter().flatten().count();
    let first = ranks.iter().filter(|rank| **rank == Some(1)).count();
    println!(
        "\nMRR@{DEPTH} {mrr:.3}, first {first}/{total}, in top {DEPTH} {found}/{total}",
        total = ranks.len()
    );
    Ok(mrr)
}

fn rank(hits: &[Hit], expect: &[String]) -> Option<u32> {
    (1..).zip(hits).find_map(|(rank, hit)| {
        expect
            .iter()
            .filter_map(|answer| answer.split_once('#'))
            .any(|(path, name)| {
                Path::new(&hit.source.path).ends_with(path) && hit.source.name == name
            })
            .then_some(rank)
    })
}

fn mean_reciprocal_rank(ranks: &[Option<u32>]) -> f64 {
    let sum: f64 = ranks
        .iter()
        .flatten()
        .map(|rank| 1.0 / f64::from(*rank))
        .sum();
    sum / f64::from(u32::try_from(ranks.len()).unwrap_or(u32::MAX).max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_answer_counts_as_zero() {
        let mrr = mean_reciprocal_rank(&[Some(1), Some(2), None]);
        assert!((mrr - 0.5).abs() < 1e-9);
        assert!(mean_reciprocal_rank(&[]).abs() < 1e-9);
    }
}
