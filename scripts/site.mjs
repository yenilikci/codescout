// Updates the website in docs/ after the code or the tutorial changed.
//
//   docker compose up -d --wait && cargo install --locked --path . && node scripts/site.mjs
//
// codescout indexes its own source and answers the questions of the front page;
// the page shows those answers. The chapters come from docs/tutorial.md.

import { execFileSync, spawn } from 'node:child_process';
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';

const FILES = [
  'src/main.rs', 'src/index.json', 'src/chunk.rs', 'src/index.rs', 'src/search.rs', 'src/mcp.rs', 'src/serve.rs',
  'src/eval.rs', 'src/error.rs', 'ui/src/App.vibe', 'ui/src/components/CodeView.vibe', 'ui/src/components/Filter.vibe',
  'ui/src/components/ResultList.vibe', 'ui/src/api.ts', 'ui/src/code.ts', 'ui/src/main.ts', 'tests/end_to_end.rs',
];
const QUESTIONS = [
  'remove old documents', 'copy path to clipboard', 'which files changed', 'move with arrow keys',
  'cut a file into functions', 'half indexed file', 'stop evil websites reading my code',
];
/** What the page shows beside each chapter: a file, a text on the first line, and the number of lines if it is not one declaration. */
const CHAPTERS = [
  ['src/chunk.rs', 'pub(crate) fn split('],
  ['src/index.json', '"mappings"'],
  ['src/index.json', '"analysis"'],
  ['src/index.rs', 'fn refused'],
  ['src/index.rs', 'async fn sync('],
  ['src/search.rs', 'fn body('],
  ['src/search.rs', '"post_filter"', 12],
  ['src/eval.rs', 'fn mean_reciprocal_rank'],
  ['src/index.rs', 'fn about('],
  ['src/mcp.rs', 'async fn answer('],
];
const PORT = 7709;
const REPOSITORY = 'https://github.com/yenilikci/codescout';

process.chdir(join(import.meta.dirname, '..'));
const git = (...args) => execFileSync('git', args, { encoding: 'utf8' }).trim();
if (git('status', '--porcelain', '--', ...FILES)) throw new Error('commit the source first: the page links to its lines');
const commit = git('log', '-1', '--format=%H', '--', ...FILES);
const files = FILES.map((path) => ({ path, lines: readFileSync(path, 'utf8').trimEnd().split('\n') }));

/** The place of `text` in the source, or an error: the page must not point at nothing. */
function find(text, path) {
  for (const [file, { path: name, lines }] of files.entries()) {
    const line = path && name !== path ? -1 : lines.findIndex((one) => one.includes(text));
    if (line >= 0) return { file, line };
  }
  throw new Error(`"${text}" is not in ${path ?? 'the source'}; update scripts/site.mjs`);
}

/* The answers of codescout. */

/** Where the words of the question are, as [line, column, length]. */
function matches({ code, start_line }, { lines }) {
  return code.split('\n').flatMap((marked, index) => {
    const line = start_line - 1 + index;
    const found = [];
    // The code of a whole file ends with a line break, and `lines` does not.
    let column = Math.max(0, (lines[line] ?? '').indexOf(marked.replace(/[\ue000\ue001]/g, '')));
    for (const part of marked.split(/(\ue000[^\ue001]*\ue001)/)) {
      const text = part.replace(/[\ue000\ue001]/g, '');
      if (text !== part) found.push([line, column, text.length]);
      column += text.length;
    }
    return found;
  });
}

const opensearch = process.env.OPENSEARCH_URL ?? 'http://localhost:9200';
const env = { ...process.env, CODESCOUT_INDEX: 'codescout-site' };
const root = mkdtempSync(join(tmpdir(), 'codescout-site-'));
const questions = [];
let server;
try {
  for (const path of FILES) cpSync(path, join(root, path), { recursive: true });
  execFileSync('codescout', ['index', root], { env, stdio: 'inherit' });
  server = spawn('codescout', ['serve', '--port', PORT], { env, stdio: ['ignore', 'pipe', 'ignore'] });
  await new Promise((ready, failed) => {
    server.stdout.once('data', ready);
    server.once('exit', () => failed(new Error('codescout serve stopped')));
  });
  for (const text of QUESTIONS) {
    const response = await fetch(`http://localhost:${PORT}/api/search?q=${encodeURIComponent(text)}`);
    if (!response.ok) throw new Error(await response.text());
    const { total, hits } = await response.json();
    questions.push({
      text,
      total,
      hits: hits.map((hit) => {
        const file = files.findIndex(({ path }) => hit.path.endsWith(join('/', path)));
        return {
          file,
          name: hit.container ? `${hit.container}.${hit.name}` : hit.name,
          kind: hit.kind,
          score: Number(hit.score.toFixed(2)),
          line: hit.line - 1,
          start: hit.start_line - 1,
          end: hit.end_line - 1,
          marks: matches(hit, files[file]),
        };
      }),
    });
  }
} finally {
  server?.kill();
  rmSync(root, { recursive: true });
  await fetch(`${opensearch}/codescout-site`, { method: 'DELETE' });
}

/* The tutorial. This reads the Markdown that docs/tutorial.md uses, and no more. */

const escape = (text) => text.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');

function code(text) {
  const name = /^(?:\w+::)?([a-z]\w+)$/.exec(text)?.[1];
  const place = name && files.flatMap(({ path, lines }, file) => {
    const line = path.endsWith('.rs') ? lines.findIndex((one) => new RegExp(`\\bfn ${name}\\b`).test(one)) : -1;
    return line < 0 ? [] : [`${file}:${line}`];
  })[0];
  return place ? `<button type="button" data-go="${place}"><code>${text}</code></button>` : `<code>${escape(text)}</code>`;
}
const inline = (text) => text.split(/(`[^`]+`)/).map((part) => (part.startsWith('`')
  ? code(part.slice(1, -1))
  : escape(part))).join('')
  .replace(/\*\*(.+?)\*\*/g, '<strong>$1</strong>')
  .replace(/\[(.*?)\]\((.*?)\)/g, (_, label, link) => `<a href="${link.replace('../', `${REPOSITORY}/blob/${commit}/`)}">${label}</a>`);

function block(text) {
  if (text.startsWith('```')) return `<pre tabindex="0"><code>${escape(text.split('\n').slice(1, -1).join('\n'))}</code></pre>`;
  const lines = text.split('\n');
  if (text.startsWith('|')) {
    const cells = (line, tag) => `<tr>${line.split('|').slice(1, -1).map((cell) => `<${tag}>${inline(cell.trim())}</${tag}>`).join('')}</tr>`;
    return `<table><thead>${cells(lines[0], 'th')}</thead><tbody>${lines.slice(2).map((line) => cells(line, 'td')).join('')}</tbody></table>`;
  }
  const item = /^(- |\d+\. )/;
  if (item.test(text)) {
    const tag = text.startsWith('- ') ? 'ul' : 'ol';
    return `<${tag}>${lines.map((line) => `<li>${inline(line.replace(item, ''))}</li>`).join('')}</${tag}>`;
  }
  return `<p>${inline(text)}</p>`;
}

const [, ...sections] = readFileSync('docs/tutorial.md', 'utf8').trim().split(/\n(?=## )/);
if (sections.length !== CHAPTERS.length + 1) throw new Error('the chapters changed; update CHAPTERS in scripts/site.mjs');
const chapters = sections.map((section, index) => {
  const [title, ...blocks] = section.slice(3).split(/\n\n+(?![^`]*\n```(?:\n|$))/);
  const place = CHAPTERS[index] && find(CHAPTERS[index][1], CHAPTERS[index][0]);
  const target = place ? ` data-place="${[place.file, place.line, ...CHAPTERS[index].slice(2)].join(':')}"` : '';
  return `<section class="chapter"${target}>\n<h2>${inline(title)}</h2>\n${blocks.map(block).join('\n')}\n</section>`;
});

const page = join('docs', 'index.html');
const html = readFileSync(page, 'utf8');
const parts = html.split(/(?<=<!-- chapters -->\n)[^]*(?=<!-- end of chapters -->)/);
if (parts.length !== 2) throw new Error(`${dirname(page)} has no place for the chapters`);
writeFileSync(page, `${parts[0]}${chapters.join('\n')}\n${parts[1]}`);
writeFileSync(join('docs', 'wall.json'), `${JSON.stringify({ source: `${REPOSITORY}/blob/${commit}/`, files, questions })}\n`);
console.log(`${questions.length} questions, ${files.reduce((sum, { lines }) => sum + lines.length, 0)} lines, ${sections.length} chapters`);
