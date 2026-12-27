//! Code search for your own repositories, built on OpenSearch and tree-sitter

mod chunk;
mod error;
mod eval;
mod index;
mod mcp;
mod model;
mod search;
mod serve;

use std::{
    io::{self, IsTerminal, Write},
    path::PathBuf,
    process::ExitCode,
};

use clap::{Parser, Subcommand};

use crate::{
    error::Error,
    index::Index,
    search::{Hit, MATCH_END, MATCH_START, Query},
};

/// Code search for your own repositories, built on OpenSearch and tree-sitter
#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// Address of OpenSearch.
    #[arg(long, env = "OPENSEARCH_URL", default_value = "http://localhost:9200")]
    url: String,
    /// Name of the index.
    #[arg(long, env = "CODESCOUT_INDEX", default_value = "codescout")]
    index: String,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Index source files, or update what changed since the last run.
    Index {
        /// Directories or files. Ignored and hidden files are left out.
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        /// Delete the index first. Needed after a change to its mappings.
        #[arg(long)]
        recreate: bool,
    },
    /// Find functions, types and constants.
    Search {
        /// A name or a few words. Quotes are not needed.
        #[arg(required = true)]
        query: Vec<String>,
        #[arg(long, value_parser = chunk::LANGUAGES)]
        lang: Option<String>,
        #[arg(long, value_parser = chunk::KINDS)]
        kind: Option<String>,
        /// Search only in this directory or file.
        #[arg(long)]
        path: Option<PathBuf>,
        /// How many results to show.
        #[arg(short = 'n', long, default_value_t = 10, value_parser = clap::value_parser!(u16).range(1..=1000))]
        limit: u16,
    },
    /// Serve the web interface on this computer.
    Serve {
        #[arg(long, default_value_t = 7700)]
        port: u16,
        /// Directory with the built interface.
        #[arg(long, default_value = "ui/dist")]
        ui: PathBuf,
    },
    /// Offer the search to a coding agent over MCP. The agent starts this.
    Mcp {
        /// The project to search in, updated before every search.
        #[arg(default_value = ".")]
        root: PathBuf,
    },
    /// Measure search quality with questions that have known answers.
    Eval {
        /// JSON file with the questions.
        file: PathBuf,
        /// Fail if the mean reciprocal rank is lower.
        #[arg(long)]
        min_mrr: Option<f64>,
    },
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run(Cli::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {}", error.explain());
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> Result<(), Error> {
    let index = Index::connect(&cli.url, cli.index)?;
    match cli.command {
        Command::Index { paths, recreate } => {
            index.prepare(recreate).await?;
            for path in paths {
                let summary = index.sync(&path).await?;
                println!(
                    "{}: {} indexed, {} unchanged, {} removed",
                    path.display(),
                    summary.indexed,
                    summary.unchanged,
                    summary.removed
                );
            }
        }
        Command::Search {
            query,
            lang,
            kind,
            path,
            limit,
        } => {
            let query = Query {
                text: query.join(" "),
                language: lang,
                kind,
                path: path.as_deref().map(index::absolute).transpose()?,
                limit: limit.into(),
            };
            print_hits(&index.search(&query).await?.hits);
        }
        Command::Serve { port, ui } => serve::run(index, port, &ui).await?,
        Command::Mcp { root } => mcp::run(index, &root).await?,
        Command::Eval { file, min_mrr } => {
            let actual = eval::run(&index, &file).await?;
            if let Some(required) = min_mrr.filter(|required| actual < *required) {
                return Err(Error::Quality { actual, required });
            }
        }
    }
    Ok(())
}

fn print_hits(hits: &[Hit]) {
    let mut out = io::stdout().lock();
    let colour = out.is_terminal();
    for hit in hits {
        let source = &hit.source;
        let container = source.container.as_deref().map(|name| format!("{name}."));
        // A closed pipe, as in `codescout search x | head -1`, is not an error.
        let _ = writeln!(
            out,
            "{}:{}\n  {} {}{}  ({:.1})\n  {}\n",
            source.path,
            hit.line,
            source.kind,
            container.unwrap_or_default(),
            source.name,
            hit.score,
            printable(hit.snippet(), colour)
        );
    }
    if hits.is_empty() {
        eprintln!("no results");
    }
}

/// Shows matches in bold. Drops other control characters, so that source code
/// cannot send escape sequences to the terminal.
fn printable(snippet: &str, colour: bool) -> String {
    let mut text = String::with_capacity(snippet.len());
    for c in snippet.chars().take(200) {
        match c {
            MATCH_START if colour => text.push_str("\x1b[1m"),
            MATCH_END if colour => text.push_str("\x1b[0m"),
            MATCH_START | MATCH_END => {}
            c if c.is_control() => {}
            c => text.push(c),
        }
    }
    if colour {
        text.push_str("\x1b[0m");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_definition_is_valid() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }

    #[test]
    fn source_code_cannot_control_the_terminal() {
        assert_eq!(printable("\u{e000}a\u{e001}\x1b[2J", false), "a[2J");
        assert_eq!(
            printable("\u{e000}a\u{e001}\x1b", true),
            "\x1b[1ma\x1b[0m\x1b[0m"
        );
    }
}
