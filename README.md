# codescout

[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)

Code search for your own repositories, built on OpenSearch and tree-sitter.

Ask for a name or describe what the code does. codescout answers with the function and the exact line:

```sh
codescout search retry after a failure
codescout search sendWithRetry        # also finds send_with_retry
codescout search push --kind function --lang typescript --path ~/projects/queue
```

Or search in the browser:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/search-dark.png">
  <img src="docs/images/search-light.png" alt="A question in plain words finds the function that answers it, with the matching line marked in green">
</picture>

Filter by kind or language, and see how many results each one has:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/filter-dark.png">
  <img src="docs/images/filter-light.png" alt="Results for JoinSet shutdown, limited to functions, with counts for the other kinds">
</picture>

It is also a learning project. [How codescout works](docs/tutorial.md) explains, chapter by chapter, what a real search system needs: mappings, analyzers, bulk errors, incremental updates, ranking, filters with counts, measuring quality and search by meaning.

## Start

You need [Docker](https://docs.docker.com/get-started/get-docker/), [rustup](https://rustup.rs) and, for the web interface, [Node.js](https://nodejs.org) 24.15 or later.

```sh
git clone https://github.com/yenilikci/codescout
cd codescout
docker compose up -d --wait
cargo install --locked --path .

codescout index ~/projects            # run it again after changes: only those are sent
codescout search "read a config file"
```

The first run downloads a language model of about 90 MB into OpenSearch and then reads every function with it: expect a minute for 2,000 functions. The model runs on your computer. With it, a question of three words or more also finds code that uses other words.

For the web interface:

```sh
npm --prefix ui ci
npm --prefix ui run build
codescout serve                       # http://localhost:7700, from this directory
```

It is built with [vibe.js](https://vibejs.org) and [vibecn](https://vibecn.dev). Press `/` to search and the arrow keys to move through the results. **Copy path** copies `file:line`, ready to paste into a coding agent or an editor. The server answers this computer only.

It reads Rust, TypeScript, JavaScript and `.vibe` components. It leaves out hidden files, files that `.gitignore` excludes, and files over 1 MB.

> [!WARNING]
> `compose.yaml` turns off login and encryption, and accepts connections from this computer only. Do not use it on a server.

### Use it from a coding agent

codescout is also an [MCP](https://modelcontextprotocol.io) server with one tool, `search`:

```sh
claude mcp add --scope user codescout -- codescout mcp    # Claude Code
codex mcp add codescout -- codescout mcp                  # Codex
```

It searches the directory the agent was started in and updates the index before each search. Run `codescout index` on a large project first, or the first search takes minutes. To search another directory, add it after `mcp`. The other projects in the index are searched only when the agent asks for them with `everywhere`.

Results go to the agent, and so to the company behind its model: path, name and the matching line, five results unless the agent asks for more.

`--url` (or `OPENSEARCH_URL`) and `--index` (or `CODESCOUT_INDEX`) select another OpenSearch or index. Only `http` addresses without a login work. Stop OpenSearch with `docker compose down`; add `--volumes` to delete the index as well.

## Development

Requires [rustup](https://rustup.rs). The toolchain version comes from `rust-toolchain.toml`.

```sh
cargo fmt --all
scripts/check.sh   # all checks; it says what to install if a tool is missing
```

The script runs the end-to-end tests too if OpenSearch is running. `scripts/eval.sh` measures search quality.

The [website](https://yenilikci.github.io/codescout/) is in `docs/`. It shows this source code and `docs/tutorial.md`: after you commit a change to one of them, run `node scripts/site.mjs` with OpenSearch running, and commit the result.

To work on the interface, run `codescout serve` and `npm --prefix ui run dev` side by side.

On Windows, run the script from Git Bash. See [CONTRIBUTING.md](CONTRIBUTING.md) for the workflow.

## Security

Please report vulnerabilities privately, as described in [SECURITY.md](SECURITY.md).

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
