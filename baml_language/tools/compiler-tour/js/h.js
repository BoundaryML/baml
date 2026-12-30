// Small helpers for writing pages: escaping, code blocks, callouts, and SVG diagrams.

export const esc = (s) =>
  String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

const KEYWORDS = new Set(
  `fn function let if else while for in return match class enum type async await spawn import pub struct impl use mut const
   goto branch call switch unreachable drop block local func module export param result loop br br_if br_table end then
   true false null int float string bool void i32 i64 f64 v128`.split(/\s+/),
);

// One regular expression pass: comments, strings, numbers, words. Good enough for short teaching snippets.
export function highlight(text) {
  const re = /(\/\/[^\n]*|;;[^\n]*|;[^\n]*$)|("(?:[^"\\\n]|\\.)*")|(\b0x[0-9a-fA-F_]+\b|\b\d[\d_]*(?:\.\d+)?\b)|([A-Za-z_$%][\w$.]*)/gm;
  let out = "";
  let last = 0;
  for (const m of text.matchAll(re)) {
    out += esc(text.slice(last, m.index));
    const [all, comment, str, num, word] = m;
    if (comment) out += `<i class="c">${esc(all)}</i>`;
    else if (str) out += `<i class="s">${esc(all)}</i>`;
    else if (num) out += `<i class="n">${esc(all)}</i>`;
    else if (KEYWORDS.has(word)) out += `<i class="k">${esc(all)}</i>`;
    else if (/^(bb\d+|_\d+|v\d+|x\d+|block\d+|\$\w+|%\w+)$/.test(word)) out += `<i class="v">${esc(all)}</i>`;
    else out += esc(all);
    last = m.index + all.length;
  }
  return out + esc(text.slice(last));
}

// A labelled code block. `label` names the language or the file it came from.
export function code(label, text) {
  const body = text.replace(/^\n/, "").replace(/\s+$/, "");
  return `<figure class="code"><figcaption>${esc(label)}</figcaption><pre>${highlight(body)}</pre></figure>`;
}

export const note = (kind, title, html) =>
  `<aside class="note note-${kind}"><b>${esc(title)}</b><div>${html}</div></aside>`;

// "You already know this" box: ties a compiler idea to something from the TypeScript or distributed-systems world.
export const bridge = (html) => note("bridge", "In terms you already know", html);

export const quiz = (id) => `<div class="quiz-slot" data-quiz="${id}"></div>`;

export const widget = (name, attrs = {}) =>
  `<div class="widget" data-widget="${name}" ${Object.entries(attrs)
    .map(([k, v]) => `data-${k}="${esc(v)}"`)
    .join(" ")}></div>`;

export const fig = (svg, caption) => `<figure class="fig">${svg}<figcaption>${caption}</figcaption></figure>`;

// A row of boxes joined by animated arrows. Each step: { t: title, s: subtitle, tone?: "accent" | "muted" }.
export function flow(steps, { w = 150, h = 62, gap = 44 } = {}) {
  const width = steps.length * w + (steps.length - 1) * gap + 4;
  let out = `<svg class="dia" viewBox="0 0 ${width} ${h + 4}" role="img">`;
  steps.forEach((st, i) => {
    const x = 2 + i * (w + gap);
    out += `<g class="box ${st.tone || ""}"><rect x="${x}" y="2" width="${w}" height="${h}" rx="8"/>
      <text x="${x + w / 2}" y="${st.s ? 27 : 38}" class="bt">${esc(st.t)}</text>
      ${st.s ? `<text x="${x + w / 2}" y="46" class="bs">${esc(st.s)}</text>` : ""}</g>`;
    if (i < steps.length - 1) {
      const ax = x + w;
      out += `<path class="arrow flowing" d="M${ax + 4} ${h / 2 + 2} H${ax + gap - 8}"/>
        <path class="head" d="M${ax + gap - 9} ${h / 2 - 3} l7 5 l-7 5 z"/>`;
    }
  });
  return out + "</svg>";
}

// Boxes stacked top to bottom. Each layer: { t, s, tone? }. Used for "what sits on what".
export function layers(rows, { w = 560, h = 46 } = {}) {
  const height = rows.length * (h + 8) + 4;
  let out = `<svg class="dia" viewBox="0 0 ${w + 4} ${height}" role="img">`;
  rows.forEach((r, i) => {
    const y = 2 + i * (h + 8);
    out += `<g class="box ${r.tone || ""}"><rect x="2" y="${y}" width="${w}" height="${h}" rx="8"/>
      <text x="18" y="${y + 20}" class="bt left">${esc(r.t)}</text>
      <text x="18" y="${y + 36}" class="bs left">${esc(r.s || "")}</text></g>`;
  });
  return out + "</svg>";
}

// A plain table from rows of cells. The first row is the header.
export function table(rows) {
  const [head, ...body] = rows;
  return `<div class="table-wrap"><table><thead><tr>${head.map((c) => `<th>${c}</th>`).join("")}</tr></thead><tbody>${body
    .map((r) => `<tr>${r.map((c) => `<td>${c}</td>`).join("")}</tr>`)
    .join("")}</tbody></table></div>`;
}
