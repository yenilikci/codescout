// The page has all source files of codescout on one wall. A camera flies over
// it: to the answers of a question, and to the code of each chapter.

const { abs, cos, exp, log, max, min, PI, round, sin } = Math;
const $ = (id) => document.getElementById(id);
const { source, files, questions } = await (await fetch('wall.json')).json();

const INK = '#1b1633';
const PAPER = '#e4e1f0';
/** One unit is the width of a character. */
const LINE = 2.2;
const COLUMN = 104;
const GAP = 9;
const TITLE = 8;

const canvas = $('wall');
const context = canvas.getContext('2d');
const calm = matchMedia('(prefers-reduced-motion: reduce)');
const isComment = (text) => /^\s*(\/\/|<!--)/.test(text);

/* The wall */

let wall;
function build(width, height) {
  const total = files.reduce((sum, { lines }) => sum + lines.length + TITLE + 3, 0) * LINE;
  let count = 1;
  while ((total / (count + 1)) * (width / ((count + 1) * (COLUMN + GAP))) >= height - 60) count += 1;
  const rows = [];
  const places = files.map(() => []);
  let [column, y] = [0, 0];
  const next = () => { column += 1; y = 0; };
  files.forEach(({ path, lines }, file) => {
    if (y > total / count - TITLE * LINE * 2 && column < count - 1) next();
    rows.push({ title: path.split('/').at(-1), x: column * (COLUMN + GAP), y });
    y += TITLE * LINE;
    lines.forEach((text, line) => {
      // A column ends between two declarations, so that no function is cut in two.
      if (y > total / count && column < count - 1 && !lines[line - 1]?.trim()) next();
      places[file][line] = rows.push({ text: text.slice(0, COLUMN), file, line, x: column * (COLUMN + GAP), y }) - 1;
      y += LINE;
    });
    y += 3 * LINE;
  });
  wall = { rows, places, width: count * (COLUMN + GAP) - GAP, height: max(...rows.map((row) => row.y)) + LINE };
}
const rowOf = (file, line) => wall.rows[wall.places[file][min(line, files[file].lines.length - 1)]];

/* The camera: the point x, y of the wall is at left, top of the screen, `zoom` pixels per character. */

let camera;
let flight = 0;
let shown = { hits: [], place: null };

/** The part of the window that no text covers. */
function clearing(section) {
  const [width, height] = [innerWidth, innerHeight];
  if (!section || section.classList.contains('ask')) {
    const top = $('question').getBoundingClientRect().bottom + scrollY + 18;
    const under = (width > 896 ? document.querySelector('.desk') : document.querySelector('.answer')).getBoundingClientRect().top + scrollY - 18;
    const edge = parseFloat(getComputedStyle(document.querySelector('.ask')).paddingLeft);
    return { left: edge, top: min(top, height * 0.6), right: width - edge, bottom: max(top + 120, min(under, height - 20)) };
  }
  const side = section.getBoundingClientRect();
  return width > 896
    ? { left: side.right + 40, top: 90, right: width - 24, bottom: height - 40 }
    : { left: 16, top: 64, right: width - 16, bottom: height * 0.62 };
}
function over() {
  const zoom = innerWidth / (wall.width + 4);
  return { x: wall.width / 2, y: 0, zoom, left: innerWidth / 2, top: document.querySelector('header').offsetHeight + 8 };
}
function at({ file, start, end, line = start }, space) {
  const lines = [];
  for (let index = start; index <= end; index += 1) lines.push(rowOf(file, index));
  const indent = min(...lines.filter(({ text }) => text.trim()).map(({ text }) => text.search(/\S/)));
  const wide = max(...lines.map(({ text }) => text.length)) - indent + 2;
  const tall = (space.bottom - space.top) / ((lines.length + 1) * LINE);
  const zoom = max(5.6, min(9.5, (space.right - space.left) / wide, max(7, tall)));
  const room = (space.bottom - space.top) / (LINE * zoom);
  // The whole function if it fits, else the part around the line that matters.
  const first = lines.length <= room ? start : max(start, min(line - 2, end - round(room) + 2));
  const row = rowOf(file, first);
  return { x: row.x + indent, y: row.y, zoom, left: space.left, top: space.top + 6 + max(0, (room - lines.length) / 3) * LINE * zoom };
}

function fly(to, wait = 0) {
  cancelAnimationFrame(flight);
  if (!camera || calm.matches) {
    camera = to;
    return draw();
  }
  const from = camera;
  const begin = performance.now() + wait;
  // Far away: rise first, so that the reader sees where the next place is.
  const far = min(1, (abs(to.x - from.x) + abs(to.y - from.y)) / 160) * (from.zoom > 3 && to.zoom > 3 ? 1.1 : 0);
  const step = (now) => {
    const part = min(1, max(0, (now - begin) / 1150));
    const ease = (1 - cos(PI * part)) / 2;
    const mix = (a, b) => a + (b - a) * ease;
    camera = {
      x: mix(from.x, to.x),
      y: mix(from.y, to.y),
      left: mix(from.left, to.left),
      top: mix(from.top, to.top),
      zoom: exp(mix(log(from.zoom), log(to.zoom)) - far * sin(PI * part)),
    };
    draw();
    if (part < 1) flight = requestAnimationFrame(step);
  };
  flight = requestAnimationFrame(step);
}

function draw() {
  const { x, y, zoom, left, top } = camera;
  const [width, height] = [innerWidth, innerHeight];
  const toX = (value) => (value - x) * zoom + left;
  const toY = (value) => (value - y) * zoom + top;
  context.setTransform(devicePixelRatio, 0, 0, devicePixelRatio, 0, 0);
  context.fillStyle = PAPER;
  context.fillRect(0, 0, width, height);
  // From above, whole blocks shine. Up close, the words do.
  const near = min(1, max(0, (zoom - 2) / 3));

  const block = (file, start, end, strength) => {
    context.globalAlpha = strength * (0.95 - 0.68 * near);
    context.fillStyle = '#45e68c';
    // One area for each column that the block is in.
    for (let line = start; line <= end; line += 1) {
      const first = rowOf(file, line);
      while (line < end && rowOf(file, line + 1).x === first.x) line += 1;
      context.fillRect(toX(first.x - 1), toY(first.y), (COLUMN + 2) * zoom, (rowOf(file, line).y - first.y + LINE) * zoom);
    }
  };
  const best = shown.hits[0]?.score;
  for (const hit of shown.hits) block(hit.file, hit.start, hit.end, max(0.12, (hit.score / best) ** 1.6));
  if (shown.place) block(shown.place.file, shown.place.start, shown.place.end, 0.8);
  context.globalAlpha = near;
  for (const hit of shown.hits) {
    for (const [line, column, length] of hit.marks) {
      const row = rowOf(hit.file, line);
      context.fillRect(toX(row.x + column), toY(row.y) + zoom * 0.15, length * zoom, (LINE - 0.3) * zoom);
    }
  }

  const { place } = shown;
  context.textBaseline = 'middle';
  context.fillStyle = INK;
  const plain = `400 ${zoom / 0.6}px "Red Hat Mono"`;
  context.font = plain;
  for (const row of wall.rows) {
    const [rowX, rowY] = [toX(row.x), toY(row.y)];
    if (rowY > height || rowY + TITLE * LINE * zoom < 0 || rowX > width || rowX + COLUMN * zoom < 0) continue;
    if (row.title) {
      context.globalAlpha = 1;
      context.font = `700 ${(zoom / 0.6) * 5}px "Red Hat Mono"`;
      context.fillText(row.title, rowX, rowY + TITLE * LINE * zoom * 0.45);
      context.font = plain;
      continue;
    }
    const isInside = !place || (row.file === place.file && row.line >= place.start && row.line <= place.end);
    context.globalAlpha = (isComment(row.text) ? 0.66 : 1) * (isInside ? 1 : 1 - 0.62 * near);
    context.fillText(row.text, rowX, rowY + (LINE * zoom) / 2);
  }
  context.globalAlpha = 1;
}

/* Questions */

let question = questions[0];
let answer = question.hits[0];
let typing = 0;

function look(hit) {
  answer = hit;
  for (const button of $('hits').querySelectorAll('button')) button.toggleAttribute('aria-current', button.hit === hit);
  $('whole').setAttribute('aria-pressed', String(!hit));
  $('whole').textContent = hit || !question.hits.length ? 'See the whole program' : 'Back to the best answer';
  $('whole').hidden = !question.hits.length;
  shown = { hits: question.hits, place: hit && { ...hit } };
}
const visit = (hit, wait) => {
  look(hit);
  fly(hit ? at(hit, clearing()) : over(), wait);
};

function ask(next) {
  question = next;
  clearInterval(typing);
  const { text, total, hits } = question;
  $('total').textContent = hits.length
    ? `${total} results. The best ones:`
    : 'No results. The code for this exists, but it uses other words. Chapter 8 measures such misses.';
  $('hits').replaceChildren(...hits.slice(0, 3).map((hit) => {
    const button = Object.assign(document.createElement('button'), { type: 'button', hit });
    const [name, score, path] = ['b', 'i', 'span'].map((tag) => document.createElement(tag));
    name.textContent = hit.name;
    score.textContent = hit.score.toFixed(1);
    score.style.fontStyle = 'normal';
    score.title = 'Score';
    path.textContent = `${files[hit.file].path}:${hit.line + 1}`;
    button.append(name, score, path);
    button.addEventListener('click', () => visit(hit));
    const item = document.createElement('li');
    item.append(button);
    return item;
  }));
  const settle = () => {
    look(undefined);
    fly(over());
    if (hits.length) {
      look(hits[0]);
      shown.place = null;
      typing = setTimeout(() => visit(hits[0]), calm.matches ? 0 : 1900);
    }
  };
  if (calm.matches) {
    $('question').textContent = text;
    return settle();
  }
  // The full text sets the size, so that the page does not move while it is typed.
  let length = 0;
  typing = setInterval(() => {
    length += 1;
    $('question').textContent = text.slice(0, length);
    if (length === text.length) {
      clearInterval(typing);
      settle();
    }
  }, 38);
}

$('questions').append(...questions.map((one, index) => {
  const label = document.createElement('label');
  const input = Object.assign(document.createElement('input'), { type: 'radio', name: 'question', checked: index === 0 });
  input.addEventListener('change', () => ask(one));
  const text = document.createElement('span');
  text.textContent = one.text;
  label.append(input, text);
  return label;
}));
$('whole').addEventListener('click', () => {
  clearInterval(typing);
  visit(answer ? undefined : question.hits[0]);
});

/* Chapters */

const sections = [...document.querySelectorAll('.ask, .intro, .chapter')];
let current = sections[0];

function show(section) {
  current = section;
  clearInterval(typing);
  if (section.classList.contains('ask')) {
    $('question').textContent = question.text;
    return visit(answer ?? question.hits[0]);
  }
  if (!section.dataset.place) {
    shown = { hits: [], place: null };
    return fly(over());
  }
  const [file, start, count] = section.dataset.place.split(':').map(Number);
  const place = count ? { file, start, end: start + count - 1 } : declaration(file, start);
  shown = { hits: [], place };
  return fly(at(place, clearing(section)));
}
addEventListener('scroll', () => {
  const next = sections.findLast((section) => section.getBoundingClientRect().top < innerHeight * 0.62);
  if (next && next !== current) show(next);
}, { passive: true });

/** The declaration that begins at a line: up to the next line with the same indent. */
function declaration(file, start) {
  const { lines } = files[file];
  const indent = lines[start].search(/\S/);
  const end = lines.findIndex((text, line) => line > start && text.trim() && text.search(/\S/) <= indent && /^\s*[}\]]/.test(text));
  return { file, start, end: end < 0 ? min(start + 20, lines.length - 1) : end };
}
document.querySelector('main').addEventListener('click', ({ target }) => {
  const button = target.closest('[data-go]');
  if (!button) return;
  const place = declaration(...button.dataset.go.split(':').map(Number));
  shown = { hits: [], place };
  fly(at(place, clearing(button.closest('section'))));
});

/** A click on the wall goes to that place, and a second click opens the line on GitHub. */
canvas.addEventListener('click', ({ clientX, clientY }) => {
  clearInterval(typing);
  const x = (clientX - camera.left) / camera.zoom + camera.x;
  const y = (clientY - camera.top) / camera.zoom + camera.y;
  const row = wall.rows.find((one) => one.text !== undefined && x >= one.x && x < one.x + COLUMN && y >= one.y && y < one.y + LINE);
  if (!row) return;
  if (camera.zoom > 4) {
    open(`${source}${files[row.file].path}#L${row.line + 1}`, '_blank', 'noopener');
    return;
  }
  const place = { file: row.file, start: max(0, row.line - 8), end: min(files[row.file].lines.length - 1, row.line + 14), line: row.line };
  shown = { ...shown, place };
  $('whole').textContent = 'Back to the best answer';
  answer = undefined;
  fly(at(place, clearing(current)));
});

let size = '';
function resize() {
  const next = `${innerWidth} ${innerHeight} ${devicePixelRatio}`;
  if (next === size) return;
  // The address bar of a phone comes and goes: that changes only the height.
  const isNew = !size || size.split(' ')[0] !== String(innerWidth);
  size = next;
  canvas.width = innerWidth * devicePixelRatio;
  canvas.height = innerHeight * devicePixelRatio;
  if (isNew) {
    build(innerWidth, innerHeight);
    camera = over();
    if (shown.hits.length || shown.place) show(current);
  }
  draw();
}
await Promise.all([document.fonts.load('400 16px "Red Hat Mono"'), document.fonts.load('700 16px "Red Hat Mono"')]);
addEventListener('resize', resize);
resize();
sections.find((section) => section.getBoundingClientRect().bottom > 0)?.classList.contains('ask') === false
  ? dispatchEvent(new Event('scroll'))
  : ask(question);
