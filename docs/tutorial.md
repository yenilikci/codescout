# How codescout works

Ten short chapters. Each one takes a problem that real search systems have, shows the code that solves it, and ends with something to try.

Start OpenSearch and index any folder with Rust, TypeScript, JavaScript or vibe.js in it:

```sh
docker compose up -d --wait
cargo run --release -- index ~/projects
```

## 1. What is a document?

The first decision in any search system is what one result should be. If a document is a whole file, a match in a 2,000-line file tells you little. If it is one line, the words of a question rarely meet in one place.

codescout makes one document per function, type or constant. [`src/chunk.rs`](../src/chunk.rs) parses each file with tree-sitter and walks the syntax tree. Three details matter:

- The comment above a function goes into its own field, `doc`. It is often the only text written in the words people search with.
- A method gets a `container`, the class or `impl` it belongs to, so "JobQueue push" can match both words.
- What is left over (imports, top-level calls, tests written as calls) becomes one `module` document. Nothing in a file is unsearchable, and every file has at least one document. Chapter 5 relies on that.

A `.vibe` component holds TypeScript, a template and styles in one file. No second parser is needed: `only_script` replaces everything outside `<script>` with spaces and hands the rest to the TypeScript grammar. Spaces, and not a shorter text, because then every position in the tree still fits the original file. The template stays searchable in a `component` document.

**Try it:** `declaration` does not know about `mod` blocks or `export default` expressions. Add one, raise `FORMAT`, and index again.

The same trick opens macro calls. tree-sitter does not look inside them, but tokio declares functions such as `spawn` inside `cfg_rt! { ... }`. `open_macros` replaces `cfg_rt! {` and its `}` with spaces, if what is between them is plain Rust.

**Known limit:** a macro with a language of its own, such as `mock! { ... }`, stays closed. What it declares ends up in the `module` document.

## 2. Mapping: `text` or `keyword`?

[`src/index.json`](../src/index.json) declares every field.

- `text` is split into words, for searching: `name`, `doc`, `code`.
- `keyword` is kept whole, for filters, exact matches and aggregations: `language`, `kind`, `path`.
- `name` and `path` are both. `name.exact` finds the one function called `push`, not every name that contains it.

`"dynamic": "strict"` makes OpenSearch reject a field it does not know. Without it a typo in a field name creates a new field, with a guessed type, and nobody notices.

The type of an existing field cannot be changed. codescout stores a hash of this file in the mapping's `_meta`. If they differ, it asks for `--recreate` instead of searching with the wrong analyzers.

## 3. Analyzers: `sendWithRetry` is three words

The standard analyzer sees `sendWithRetry` as one word, so a search for "retry" misses it. The `code_index` analyzer cuts at punctuation, then at case changes and underscores:

```sh
curl -s 'localhost:9200/codescout/_analyze?filter_path=tokens.token' \
  -H 'content-type: application/json' \
  -d '{ "analyzer": "code_index", "text": "sendWithRetry(max_attempts)" }'
```

There are two analyzers because the two sides have different needs:

- When indexing, the whole word is kept next to its parts, so `sendwithretry` also matches.
- When searching, only the parts are used. That makes `sendWithRetry` find `send_with_retry`.

`kstem` reduces English word forms, so "retries" can find "retry".

**Try it:** remove `kstem` from both analyzers and run `scripts/eval.sh` (chapter 8). Did the score drop?

## 4. Bulk requests can half fail

A bulk request that answers `200 OK` may still have failed for some documents. The result of each one is in `items`. `refused` in [`src/index.rs`](../src/index.rs) sorts them into three groups:

| Status | Meaning | Action |
|---|---|---|
| 2xx | stored | done |
| 429 | OpenSearch is busy | send only these again, after a longer and longer wait |
| other | the document is wrong | stop and report it; sending it again cannot help |

Sending again is safe because the id is computed from the content. The same document overwrites itself.

Batches are cut by size (512 KB), not by count: 1,000 documents can be 100 KB or 100 MB. Without the model of chapter 9, batches of 5 MB would be faster.

The Rust client adds a trap of its own. It returns `Ok` for a 404 or 500, and only a failed connection is an `Err`. `json` in [`src/error.rs`](../src/error.rs) turns an error status into an error.

## 5. Keeping up with changes

Indexing everything again for one changed file is slow. `sync` compares two lists:

1. Every file gets a `revision`: a hash of its path and content.
2. A `composite` aggregation reads all revisions already in the index. Unlike a `terms` aggregation, it can page through any number of them.
3. A revision only on disk is new, so it is indexed. A revision only in the index belongs to a changed or deleted file, so it is removed.

The order matters: new documents go in **before** old ones go out. A crash in between leaves duplicates, which the next run removes. The other order would leave a gap.

A crash in the middle of an upload is worse: the revision is in the index, but some of its documents are missing. That is why every document stores `file_chunks`. If the count does not match, the file is sent again. The test `a_half_indexed_file_is_repaired` deletes a document to prove it.

A write is not visible to searches until the next refresh. `sync` refreshes once at the start and once at the end, not after every batch, because a refresh is expensive.

## 6. The query

`Query::body` in [`src/search.rs`](../src/search.rs) builds the query from these parts:

- **`multi_match`** searches five fields. `cross_fields` treats them as one big field, so "JobQueue push" matches when the first word is in `container` and the second in `name`.
- **`match_bool_prefix`** is for search while typing: the last word may be half finished, so `sendWi` already finds `sendWithRetry`. `dis_max` takes the better of the two scores instead of adding them.
- **`should`** gives extra points when the question is exactly the name.
- **`boosting`** halves the score of `module` documents. They are leftovers, and a declaration is the better answer. They still appear when nothing else matches.
- **`filter`** holds the folder. A filter answers yes or no: it does not change the score, and OpenSearch can cache it.

To see where a score comes from, add `"explain": true` to a query.

The highlighter returns the code with markers around each match. codescout picks the line with the most different matches and adds the first line of the chunk: that is how a result points to the exact line. One surprise: the highlighter trims the text it returns, so line breaks at the start disappear and the line number comes out too low. `Hit::from_json` puts them back.

A `_score` only orders the results of one query. 12.0 for one question and 8.0 for another says nothing about which answer is better, so never use a fixed score as a limit.

## 7. Filters with counts

The web interface shows how many results each kind has: `function 133`, `class 4`. A `terms` aggregation counts them in the same request as the search.

There is a trap. If the chosen kind were a normal `filter`, choosing "function" would make every other count disappear, and there would be nothing left to switch to. A `post_filter` runs after the aggregations: it narrows the results but not the counts.

The price is that OpenSearch scores documents it then throws away. That is why the folder, which has no counts, stays in `filter`.

**Try it:** the counts ignore both choices, so with "rust" chosen the kinds still count every language. Give each aggregation a `filter` with the other choice.

## 8. Is it any good?

Without a measurement, every change to a boost is a guess: it fixes the query you are looking at and may break ten others.

[`eval/questions.json`](../eval/questions.json) has questions with known answers, about three crates this project depends on. `Cargo.lock` pins their versions, so everyone gets the same result:

```sh
scripts/eval.sh
```

It prints the position of the first right answer to each question, and the mean reciprocal rank (MRR): 1.0 if the right answer always comes first, 0.5 if it is always second.

After updating `tokio`, `clap` or `ignore`, update the versions in the questions too.

This is how the query got its numbers. The first version had `name^4`, no `tie_breaker` and no `boosting`, and scored 0.539. The changes brought it to 0.587. `best_fields` scored a little higher, 0.603, but it scores each field on its own: for "Semaphore acquire" it puts `try_acquire` above the method that is called exactly `acquire`. With 25 questions, such a small difference is noise: do not give up a behaviour you can explain for it.

Those numbers are from the first 25 questions, with a search for words only. Questions in other words fail that way, and chapter 9 is about them.

**Try it:** add five questions of your own. Write the expected answer before you look at the results, or you will only measure what already works.

## 9. Finding meaning

"Skip files larger than a size" is answered by `max_filesize`, whose comment says "ignore files above the specified limit". No analyzer connects the two. A model does: it turns a text into 384 numbers, and texts with a similar meaning get similar numbers.

The model runs inside OpenSearch, so no code leaves the computer. [`src/model.rs`](../src/model.rs) installs it. The rest is one field in `src/index.json`: a `semantic` field sends its text to the model while indexing and stores the numbers. `about` in [`src/index.rs`](../src/index.rs) writes that text. It holds the name in plain words and the comment, and the code only if there is no comment.

`Query::body` then asks two questions in one `hybrid` query: which documents share the words, and which are close in meaning. Their scores have different scales, so `min_max` moves both to 0..1 before they are added. `window_size` matters here: the lowest score in the window becomes 0, so another window gives another order.

Questions of one or two words skip the model. They are names, and the words alone find names better.

What it brought, as MRR on the questions of chapter 8. The second half was written before the model was tried, with words that the code does not use. The words score higher here than in chapter 8, because functions inside macro calls were added later:

| | Questions 1-25 | Questions 26-50 |
|---|---|---|
| Words | 0.643 | 0.133 |
| Words and meaning | 0.701 | 0.297 |

What it costs: indexing is about 20 times slower, OpenSearch needs about 1 GB more memory, and it loads the model for up to a minute after each start. Searches use the words alone until then.

Four things that were tried and left out:

- The model reads the code as well as the comment. It was better at vectors alone and worse in the combination.
- `all-MiniLM-L6-v2`, the usual first choice, was worse. The chosen model was trained on questions and answers.
- A neural sparse model, which adds related words to each document, encoded 7 documents a second. The chosen one does 35 or more.
- A search pipeline with a `normalization-processor` instead of `fusion`. With aggregations in the request, it ignored the window size.

**Known limit:** the nearest documents are always found, however far away they are. A question of three words or more never gives an empty result.

**Try it:** change the `weights` and run `scripts/eval.sh`. Then look at the questions that got worse, not only at the average.

## 10. When an agent is the user

[`src/mcp.rs`](../src/mcp.rs) offers the same search to coding agents over the Model Context Protocol. The query does not change. What makes a good answer does:

- **Short.** A person skims fifty results. An agent pays for every word of them, so it gets five, without the code but with line numbers. It can open the file itself.
- **Fresh.** An agent changes a file and searches for the change a second later. The index is updated before each search, which only the revisions of chapter 5 make fast enough.
- **Limited.** The index may hold private projects next to the one at hand. Other projects are searched only when the agent sets `everywhere`.
- **Honest about failure.** If OpenSearch is down, the answer says so and suggests grep. An empty result would tell the agent that the code does not exist.

Agents send several calls at once, so updates wait for each other. Two agents can still update the same project at the same time. Both add the same documents under the same ids, and `conflicts=proceed` lets both remove the same old ones.

## Where to go next

- **Zero-downtime mapping changes:** `--recreate` leaves you without results until indexing ends. Build a second index next to the first, then move an alias to it in one step.
- **A better reader:** a cross-encoder reads the question and a result together and orders the best 20 again. It is more exact than comparing numbers, and slower.
- **A model for code:** the one used here was trained on prose. Models trained on code exist, but OpenSearch does not offer one ready to install.
