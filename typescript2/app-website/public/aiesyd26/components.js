(() => {
  const RUNGS = [
    { n: 0, t: "Static workflow", s: "you write every step" },
    { n: 1, t: "Picks one tool per turn", s: "tool calling, MCP" },
    { n: 2, t: "Writes the whole program", s: "code mode" },
    { n: 3, t: "Keeps and edits its code", s: "ARC agent, Prime Agent" },
    { n: 4, t: "Decides almost everything", s: "Freehand" },
  ];

  Deck.ladder = ({ cur = null, done = [], style = "", small = false, attrs = {}, hideSub = false } = {}) => {
    const rows = [...RUNGS].reverse().map((r) => {
      const cls = [r.n === cur ? "cur" : "", done.includes(r.n) ? "done" : "", r.n === 0 ? "wf" : ""].join(" ");
      return `<div class="rung ${cls}" data-rung="${r.n}" ${attrs[r.n] || ""}>
        <span class="rn">${r.n}</span><span class="rt"><b>${r.t}</b>${small || hideSub ? "" : `<small>${r.s}</small>`}</span></div>`;
    }).join("");
    return `<div class="ladder ${small ? "small" : ""}" style="${style}">
      <div class="lad-agent lbl">agent</div>${rows}</div>`;
  };
  Deck.RUNGS = RUNGS;

  Deck.code = (name, { file = "", hl = "", style = "", lineAttrs = {}, size = 26 } = {}) => {
    const lines = (Deck.CODE || {})[name];
    if (!lines) return `<div class="code missing" style="${style}">missing code: ${name} (run node talk/tools/hl.mjs)</div>`;
    const hls = new Set();
    hl.split(",").filter(Boolean).forEach((p) => { const [a, b] = p.split("-").map(Number); for (let i = a; i <= (b || a); i++) hls.add(i); });
    const body = lines.map((l, i) => `<span class="ln${hls.has(i + 1) ? " hl" : ""}" ${lineAttrs[i + 1] || ""}>${l}</span>`).join("");
    return `<figure class="code" style="font-size:${size}px;${style}">${file ? `<div class="code-file">${file}</div>` : ""}<pre><code>${body}</code></pre></figure>`;
  };

  Deck.term = (title, lines, { style = "", size = 26 } = {}) => {
    const esc = (s) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;");
    const body = lines.map((l) => {
      const [at, t] = Array.isArray(l) ? l : [null, l];
      const a = at === null ? "" : `data-at="${at}" data-anim="fade"`;
      if (t.startsWith("$ ")) return `<span class="l cmd" ${a}><span class="p">$</span> ${esc(t.slice(2))}</span>`;
      if (t.startsWith("# ")) return `<span class="l note" ${a}>${esc(t.slice(2))}</span>`;
      return `<span class="l out" ${a}>${esc(t) || " "}</span>`;
    }).join("");
    return `<div class="term" style="font-size:${size}px;${style}"><div class="term-bar"><span class="term-title">${title}</span></div><pre>${body}</pre></div>`;
  };
})();
