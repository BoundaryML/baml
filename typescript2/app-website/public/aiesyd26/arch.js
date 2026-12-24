// The workshop kit: the guide's architecture figure, the prompt slide, and chapter helpers.
// Load after components.js, before slides/*.js. Documented in README.md, "Workshop kit".
//
//   Deck.arch(opts)              the architecture figure ("The system after section N"), as HTML
//   Deck.prompt(n, opts)         adds an "In the app" slide: what to type into the chat app you're building;
//                                Deck.promptCorner(text, opts) the corner copy
//   Deck.build(n)                adds a "Tell Claude Code" slide: the prompt for your coding agent that builds
//                                chapter n. Added on its own just before the chapter's "Check out, run" slide.
//   Deck.chapter(n, notes, opts) adds the chapter title slide
//   Deck.problem(n, text, notes, opts)     adds "the problem" slide
//   Deck.checkpoint(n, text, notes, opts)  adds the checkpoint slide, with the small ladder
//   Deck.checkout(n, lines, opts)          a terminal that checks out the chapter's tag(s)
//   Deck.ch(n)                   the chapter table: title, guide anchor, tags, rung, path, ...
(() => {
  // ---- the guide's boxes (page/workshop.src.html, #arch). s = the step (git tag) that adds it.
  // c = column (0 browser, 1 and 2 inside the BAML process, 3 outside services), r = row.
  const BOXES = [
    { k: "browser", t: "browser", sub: "web/index.html", s: 1, c: 0, r: 0 },
    { k: "server", t: "http.Server", sub: "routes, event stream", s: 1, c: 1, r: 1 },
    { k: "loop", t: "agent loop", sub: "NextStep, then act", s: 4, c: 2, r: 1 },
    { k: "sandbox", t: "sandbox", sub: "create_baml_program, call_any", s: 5, c: 1, r: 2 },
    { k: "toolbox", t: "toolbox", sub: "validate, save, load", s: 7, c: 2, r: 2 },
    { k: "reflection", t: "reflection", sub: "signatures for UI and prompt", s: 7, c: 1, r: 3 },
    { k: "chats", t: "chat store", sub: "one JSON file per chat", s: 10, c: 2, r: 3 },
    { k: "mail", t: "mail API", sub: "/mail/send, a switch", s: 7, c: 1, r: 4 },
    { k: "search", t: "search", sub: "look tools up, not list them", s: 8, c: 2, r: 4 },
    { k: "approvals", t: "approvals", sub: "pause, save, resume", s: 12, c: 1, r: 5 },
    { k: "memory", t: "memory", sub: "MEMORY.md, every prompt", s: 14, c: 2, r: 5 },
    { k: "secrets", t: "secrets", sub: "names to the model, values on disk", s: 13, c: 1, r: 6 },
    { k: "users", t: "user tags", sub: "trace.context: who, which chat", s: 15, c: 2, r: 6 },
    { k: "model", t: "model", sub: "Claude Code or an API", s: 2, c: 3, r: 0, link: "prompt" },
    { k: "apis", t: "public APIs", sub: "Hacker News, PokeAPI", s: 3, c: 3, r: 1, link: "HTTP" },
    { k: "cloud", t: "Boundary Cloud", sub: "traces, queries, dashboard", s: 6, c: 3, r: 2, link: "spans" },
  ];
  const BOX = Object.fromEntries(BOXES.map((b) => [b.k, b]));
  // the chapter that builds each step (steps 2 and 3 are both built in chapter 3)
  const STEP_CH = (s) => (s === 2 || s === 3 ? 3 : s);

  // ---- the chapters. Titles and anchors are the guide's h2s; paths are its figure.grow data-path,
  // except chapter 3's, which the guide doesn't have (marked "deck").
  // from..upto: the steps whose boxes are new in this chapter. rung: the autonomy rung (or "strict").
  const T = (n, title, anchor, tags, section, rung, extra = {}) => ({ n, title, anchor, tags, section, rung, from: n, upto: n, hot: [], path: null, ...extra });
  const CH = {
    1: T(1, "Overview", "overview", ["step-1"], "primer", null, { from: 1, upto: 1 }),
    2: T(2, "Dynamic compilation", "dynamic-compilation", [], "primer", null, { from: 2, upto: 1 }),
    3: T(3, "A first agent", "build-chat", ["step-2", "step-3"], "loop", 1,
      { from: 2, upto: 3, path: "a question: browser server model apis | tools: loops for us", pathFrom: "deck" }),
    4: T(4, "Our own loop", "build-agent", ["step-4"], "loop", 1,
      { hot: ["model"], path: "one turn: loop model loop apis | then again, until it replies" }),
    5: T(5, "Make it dynamic: code mode", "code-mode", ["step-5"], "loop", 2,
      { hot: ["loop", "model"], path: "one turn: loop model sandbox apis | many calls in one program" }),
    6: T(6, "Emitting events", "observe", ["step-6"], "tools", "strict", { hot: ["loop", "sandbox"] }),
    7: T(7, "Tools the agent makes itself", "save-tools", ["step-7"], "tools", 3, { hot: ["sandbox"] }),
    8: T(8, "Save context with search tool", "search", ["step-8"], "tools", 2,
      { hot: ["search"], path: "a request: loop search sandbox mail | the agent's own code" }),
    9: T(9, "A dashboard for the agent", "dashboard", ["step-9"], "tools", "strict", { hot: ["cloud"] }),
    10: T(10, "Remember conversations", "persist", ["step-10"], "tools", null, { hot: ["loop"] }),
    11: T(11, "Repair a broken tool", "repair", ["step-11"], "repair", 3,
      { hot: ["loop", "sandbox", "toolbox"], path: "the self-repair loop: sandbox mail loop toolbox sandbox | until the email sends" }),
    12: T(12, "Human approvals", "approvals", ["step-12"], "repair", "strict",
      { hot: ["loop", "chats", "browser"], path: "a paused step: sandbox approvals chats browser loop sandbox | after you approve" }),
    13: T(13, "Keep keys secret", "secrets", ["step-13"], "repair", "strict",
      { hot: ["sandbox"], path: "the key: browser secrets sandbox | never the model" }),
    14: T(14, "Remember how you like it", "memory", ["step-14"], "repair", 3, { hot: ["loop", "model"] }),
    15: T(15, "Track users", "users", ["step-15"], "repair", "strict", { hot: ["cloud"] }),
    16: T(16, "Summary", "summary", [], "qa", null, { from: 16, upto: 15 }),
  };
  // steps 9 (dashboard) and 6 share the cloud box; step 9 adds no box, so it marks cloud as new
  CH[9].fresh = ["cloud"];
  // the highest rung reached by the end of each chapter, for the ladder
  const reached = (n) => [1, 2, 3].filter((r) => Object.values(CH).some((c) => c.n <= n && c.rung === r));
  Deck.ch = (n) => CH[n];
  Deck.ARCH_BOXES = BOXES;

  // ---- the outline: the guide's contents, down the right side of every chapter slide (ids ch<n>...).
  // Each chapter lists the guide's h3s as [anchor, title]. Keep these in step with the guide.
  const SUBS = {
    1: [["what-you-build", "What we're building"], ["before-you-begin", "Before you begin"], ["verify-setup", "Check your setup"]],
    2: [["code-mode-why", "Code mode"], ["what-is-it", "Dynamic compilation"], ["ways", "Ways to do it"],
      ["where-code-runs", "Where does the code run?"], ["security", "Security"]],
    3: [["serve-ui", "Set up the UI"], ["what-is-an-agent", "An agent is just a while loop"], ["ai-function", "AI functions"],
      ["client", "Clients"], ["http-tool", "Give it a tool"]],
    4: [["agent-loop", "Let the model choose"], ["history", "Watch the history grow"]],
    5: [["return-code", "Return code, not a request"], ["timeouts", "When the code never finishes"], ["run-again", "Run it again"]],
    6: [["trace", "Trace calls"], ["query", "Query it with BAML Query"]],
    7: [["problem", "The problem"], ["about-reflection", "Reflection: holding up a mirror"], ["reflect-api", "Reflection playground"],
      ["tools-how", "Build dynamic tools"], ["validate-save", "Store and load them"], ["exercise", "Chat with it"],
      ["mail-api", "A mail API to play with"]],
    8: [["search-why", "The problem"], ["search-how", "Search and describe"], ["search-run", "Run it again"], ["search-try", "Try it"]],
    9: [["dashboard-why", "The problem"], ["dashboard-build", "Build it"], ["dashboard-rules", "Rules for a Boundary dashboard"],
      ["dashboard-preview", "Preview it, then upload it"]],
    10: [["save-chats", "Save each chat to a file"], ["events", "Show what the agent is doing"]],
    11: [["mail-tool", "Save a mail tool"], ["break-it", "Break it"], ["how-repair", "How it fixes itself"]],
    12: [["approvals-why", "What should happen?"], ["approvals-how", "How it works"]],
    13: [["secrets-why", "Don't paste keys into the chat"], ["secrets-how", "How it works"], ["secrets-replace", "When a key is wrong"],
      ["secrets-try", "Try it"]],
    14: [["memory-why", "Things worth remembering"], ["memory-how", "How it works"], ["memory-try", "Try it"]],
    15: [["users-why", "Who is using it?"], ["users-api", "The trace context, in brief"], ["users-tag", "Tag each turn"],
      ["users-query", "Query by user"], ["users-funnel", "A funnel on the dashboard"], ["users-try", "Try it"]],
    16: [["architecture", "What we built"]],
  };
  // The guide section(s) each slide covers, lit up in the outline. Slides left out (title, arch, build,
  // checkpoint) light up none. The deck has no chapter 2 slides: the talk covers it.
  const AT = {
    "ch1-arch": "what-you-build", "ch1-setup": "verify-setup", "ch1-prompt": "verify-setup", "ch1-server": "verify-setup",
    "ch3-loop": "what-is-an-agent", "ch3-ai": ["ai-function", "client"], "ch3-tools": "http-tool", "ch3-run": "http-tool",
    "ch3-prompt": "http-tool", "ch3-watch": "http-tool",
    "ch4-union": "agent-loop", "ch4-loop": "agent-loop", "ch4-run": "history", "ch4-prompt": "history", "ch4-tape": "history",
    "ch5-problem": "return-code", "ch5-runcode": "return-code", "ch5-sandbox": "return-code", "ch5-problem-2": "timeouts",
    "ch5-watchdog": "timeouts", "ch5-timeout": "timeouts", "ch5-ends": "timeouts", "ch5-run": "run-again",
    "ch5-prompt": "run-again", "ch5-program": "run-again", "ch5-lanes": "run-again",
    "ch6-problem": "trace", "ch6-code": "trace", "ch6-wf": "query", "ch6-run": "trace", "ch6-prompt": "query",
    "ch7-problem": "problem", "ch7-mirror": ["about-reflection", "reflect-api"], "ch7-run": "exercise", "ch7-prompt": "exercise",
    "ch7-watch": ["validate-save", "exercise"],
    "ch8-problem": "search-why", "ch8-prompt-1": "search-why", "ch8-catalog": "search-how", "ch8-run": "search-run",
    "ch8-prompt-2": "search-try",
    "ch9-problem": "dashboard-why", "ch9-spans": "dashboard-why", "ch9-run": "dashboard-preview", "ch9-prompt": "dashboard-preview",
    "ch10-problem": "save-chats", "ch10-defer": "save-chats", "ch10-run": "save-chats", "ch10-prompt": "save-chats",
    "ch10-restart": "save-chats",
    "ch11-repair": "how-repair", "ch11-run": "mail-tool", "ch11-prompt-1": "mail-tool", "ch11-break": "break-it",
    "ch11-prompt-2": "break-it",
    "ch12-problem": "approvals-why", "ch12-seq": "approvals-how", "ch12-run": "approvals-how", "ch12-prompt": "approvals-why",
    "ch12-card": "approvals-why",
    "ch13-problem": "secrets-why", "ch13-seq": "secrets-how", "ch13-run": "secrets-try", "ch13-prompt-1": "secrets-why",
    "ch13-prompt-2": "secrets-replace",
    "ch14-problem": "memory-why", "ch14-memory": "memory-why", "ch14-run": "memory-try", "ch14-prompt-1": "memory-try",
    "ch14-prompt-2": "memory-try",
    "ch15-problem": "users-why", "ch15-users": ["users-tag", "users-funnel"], "ch15-run": "users-try", "ch15-prompt": "users-try",
    "ch16-arch": "architecture", "ch16-ladder": "architecture", "ch16-close": "architecture",
  };
  Deck.SUBS = SUBS;
  // Deck.aside(slide): the outline's HTML for a chapter slide, or "" for any other slide (see deck.js)
  Deck.aside = (s) => {
    const m = /^ch(\d+)(?:-|$)/.exec(s.id);
    if (!m || !CH[m[1]]) return "";
    const cur = +m[1];
    const lit = [].concat(AT[s.id] || []);
    const subs = SUBS[cur] || [];
    const first = subs.findIndex(([a]) => lit.includes(a));
    const chapters = Object.values(CH).map((c) => {
      const talk = c.n === 2;
      const st = c.n === cur ? "cur" : c.n < cur ? "done" : "next";
      const tags = c.n === cur && c.tags.length ? `<span class="o-tag">${c.tags.join(" · ")}</span>` : "";
      const head = `<div class="o-ch" ${talk ? "" : `data-go="ch${c.n}"`}><span class="o-n">${c.n}</span>
        <span class="o-t">${c.title}${talk ? ` <i>in the talk</i>` : ""}</span>${tags}</div>`;
      if (c.n !== cur) return `<li class="${st}${talk ? " talk" : ""}">${head}</li>`;
      const rows = subs.map(([a, t], i) => {
        const go = Object.keys(AT).find((id) => id.startsWith(`ch${cur}-`) && [].concat(AT[id]).includes(a));
        const ss = lit.includes(a) ? "cur" : first >= 0 && i < first ? "done" : "";
        return `<li class="${ss}${go ? "" : " skip"}" ${go ? `data-go="${go}"` : ""}><span class="o-n">${cur}.${i + 1}</span><span class="o-t">${t}</span></li>`;
      }).join("");
      return `<li class="cur">${head}<ol class="o-subs">${rows}</ol></li>`;
    }).join("");
    return `<div class="o-head"><span>Outline</span><span class="o-url">boundaryml.com${Deck.guide}</span></div><ol class="o-list">${chapters}</ol>`;
  };

  // ---- geometry, on an internal canvas (W wide), scaled to the style's width
  const W = 1680;
  function geom(small) {
    const rh = small ? 62 : 80, gap = small ? 18 : 20, top = small ? 58 : 62;
    const procX = 350, procW = 920, pad = 46, cgap = 56;
    const cw = (procW - 2 * pad - cgap) / 2;
    const colX = [0, procX + pad, procX + pad + cw + cgap, 1370];
    const colW = [250, cw, cw, 310];
    const rowY = (r) => top + (r - 1) * (rh + gap);
    const procH = rowY(6) + rh + (small ? 26 : 30);
    const mid = procH / 2;
    const outTop = mid - (3 * rh + 2 * gap) / 2;
    const rect = {};
    BOXES.forEach((b) => {
      let y;
      if (b.c === 0) y = mid - rh / 2;
      else if (b.c === 3) y = outTop + b.r * (rh + gap);
      else y = rowY(b.r);
      rect[b.k] = { x: colX[b.c], y, w: colW[b.c], h: rh, c: b.c, cx: colX[b.c] + colW[b.c] / 2, cy: y + rh / 2 };
    });
    const V = [procX + pad / 2, colX[1] + cw + cgap / 2, procX + procW - pad / 2];
    const gaps = [];
    for (let r = 1; r <= 7; r++) gaps.push(rowY(r) - gap / 2);
    return { small, rh, gap, procX, procW, procH, H: procH, rect, V, gaps };
  }

  // ---- orthogonal routes through the gaps between boxes, so a packet never crosses a box
  function route(g, A, B) {
    const a = g.rect[A], b = g.rect[B];
    if (a.c === b.c) {
      const lo = Math.min(a.y, b.y), hi = Math.max(a.y, b.y);
      const between = Object.values(g.rect).some((o) => o.c === a.c && o.y > lo && o.y < hi);
      if (!between) {
        const down = b.y > a.y;
        return [[a.cx, down ? a.y + a.h : a.y], [b.cx, down ? b.y : b.y + b.h]];
      }
      // same column, boxes between: out the side, along a lane, back in
      const right = a.c === 1 || a.c === 0;
      const lane = a.c === 1 ? g.V[1] : a.c === 2 ? g.V[1] : a.c === 3 ? g.V[2] : g.V[0];
      const sx = a.c === 2 || a.c === 3 ? a.x : a.x + a.w;
      void right;
      return [[sx, a.cy], [lane, a.cy], [lane, b.cy], [sx, b.cy]];
    }
    const d = Math.sign(b.c - a.c);
    const ax = d > 0 ? a.x + a.w : a.x, bx = d > 0 ? b.x : b.x + b.w;
    if (Math.abs(b.c - a.c) === 1) {
      const lane = g.V[Math.min(a.c, b.c)];
      if (Math.abs(a.cy - b.cy) < 1) return [[ax, a.cy], [bx, b.cy]];
      return [[ax, a.cy], [lane, a.cy], [lane, b.cy], [bx, b.cy]];
    }
    const l1 = g.V[d > 0 ? a.c : a.c - 1], l2 = g.V[d > 0 ? b.c - 1 : b.c];
    const m = (a.cy + b.cy) / 2;
    const gy = [...g.gaps].sort((p, q) => (Math.abs(p - a.cy) + Math.abs(p - b.cy) + Math.abs(p - m) * 0.01)
      - (Math.abs(q - a.cy) + Math.abs(q - b.cy) + Math.abs(q - m) * 0.01))[0];
    return [[ax, a.cy], [l1, a.cy], [l1, gy], [l2, gy], [l2, b.cy], [bx, b.cy]];
  }
  function rounded(p, r = 16) {
    // drop repeated and collinear points
    const q = p.filter((pt, i) => !i || pt[0] !== p[i - 1][0] || pt[1] !== p[i - 1][1])
      .filter((pt, i, arr) => i === 0 || i === arr.length - 1
        || !((arr[i - 1][0] === pt[0] && pt[0] === arr[i + 1][0]) || (arr[i - 1][1] === pt[1] && pt[1] === arr[i + 1][1])));
    const f = (n) => Math.round(n * 10) / 10;
    let d = `M${f(q[0][0])} ${f(q[0][1])}`;
    for (let i = 1; i < q.length - 1; i++) {
      const [px, py] = q[i - 1], [x, y] = q[i], [nx, ny] = q[i + 1];
      const l1 = Math.hypot(x - px, y - py), l2 = Math.hypot(nx - x, ny - y);
      const rr = Math.min(r, l1 / 2, l2 / 2);
      const ax = x - ((x - px) / l1) * rr, ay = y - ((y - py) / l1) * rr;
      const bx = x + ((nx - x) / l2) * rr, by = y + ((ny - y) / l2) * rr;
      d += ` L${f(ax)} ${f(ay)} Q${f(x)} ${f(y)} ${f(bx)} ${f(by)}`;
    }
    const z = q[q.length - 1];
    return d + ` L${f(z[0])} ${f(z[1])}`;
  }

  // ---- turning per-step class sets into data-on ranges
  // on: array of booleans, one per step 0..max. Returns e.g. "0-1:ghost 3:ghost" (last run open-ended)
  function ranges(on, cls) {
    const out = [];
    for (let i = 0; i < on.length; i++) {
      if (!on[i] || (i > 0 && on[i - 1])) continue;
      let j = i;
      while (j + 1 < on.length && on[j + 1]) j++;
      out.push(j === on.length - 1 ? `${i}:${cls}` : `${i}-${j}:${cls}`);
    }
    return out.join(" ");
  }
  const list = (v) => (Array.isArray(v) ? v : typeof v === "string" ? v.split(/\s+/).filter(Boolean) : []);
  const esc = (s) => String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/"/g, "&quot;");

  // parse "label: k1 k2! k3+ | end text" into { label, keys: [{k, flag}], end }
  function parsePath(p) {
    if (typeof p !== "string") return p;
    let label = "", rest = p, end = "";
    if (rest.includes(": ")) [label, rest] = [rest.slice(0, rest.indexOf(": ")), rest.slice(rest.indexOf(": ") + 2)];
    if (rest.includes(" | ")) [rest, end] = rest.split(" | ");
    const keys = rest.trim().split(/\s+/).map((t) => ({ k: t.replace(/[!+]$/, ""), flag: t.endsWith("!") ? "bad" : t.endsWith("+") ? "ok" : "" }));
    keys.forEach(({ k }) => { if (!BOX[k]) console.error(`Deck.arch: unknown box "${k}" in path "${p}"`); });
    return { label, keys, end };
  }

  let uid = 0;
  // Deck.arch(opts): see README "Workshop kit"
  Deck.arch = (opts = {}) => {
    const id = `arch${++uid}`;
    const small = !!opts.small;
    const g = geom(small);
    const ch = opts.chapter ? CH[opts.chapter] : null;
    const later = opts.later || "ghost";
    const tagMode = opts.tags === true ? "step" : opts.tags || false;

    // the states, keyed by step: { upto, fresh, hot, soon, mark, dim, later }
    const newKeys = (from, upto) => BOXES.filter((b) => b.s >= from && b.s <= upto).map((b) => b.k);
    const states = {};
    if (ch) {
      const fresh = ch.fresh || newKeys(ch.from, ch.upto);
      if (opts.build !== undefined) {
        states[0] = { upto: ch.from - 1, soon: fresh, fresh: [], hot: [] };
        states[opts.build] = { upto: ch.upto, soon: [], fresh, hot: ch.hot };
      } else {
        states[0] = { upto: ch.upto, fresh, hot: ch.hot };
      }
    } else {
      states[0] = { upto: 15 };
    }
    const own = ["upto", "fresh", "hot", "soon", "mark", "dim", "later"].filter((k) => opts[k] !== undefined);
    own.forEach((k) => { states[0][k] = opts[k]; });
    Object.entries(opts.states || {}).forEach(([k, v]) => { states[k] = { ...(states[k] || {}), ...v }; });

    // turns
    let turns = opts.turns || (opts.turn !== undefined && opts.turn !== false ? [opts.turn] : []);
    turns = turns.map((t) => (typeof t === "number" ? { at: t } : { ...t }));
    turns.forEach((t, i) => {
      t.p = parsePath(t.path || (ch && ch.path) || "");
      t.ms = t.ms || 650;
      const next = turns.slice(i + 1).find((u) => u.at > t.at);
      if (t.until === undefined && next) t.until = next.at - 1;
      t.delay = t.delay || 0;
      t.hops = t.p.keys.length - 1;
      t.last = t.perHop ? t.at + Math.max(0, t.hops - 1) : t.at;
    });

    const keys = Object.keys(states).map(Number);
    const max = Math.max(0, ...keys, ...turns.map((t) => (t.until !== undefined ? t.until + 1 : t.last)));
    // resolve each step's state, cumulatively
    const at = [];
    let cur = { upto: 15, fresh: [], hot: [], soon: [], mark: {}, dim: [], later };
    for (let k = 0; k <= max; k++) {
      if (states[k]) cur = { ...cur, ...states[k] };
      at.push(cur);
    }
    const isFresh = (st, k) => (st.fresh === true ? newKeys(ch ? ch.from : 1, st.upto).includes(k) : list(st.fresh).includes(k));
    const classesFor = (k) => {
      const box = BOX[k];
      const want = { ghost: [], hide: [], soon: [], fresh: [], hot: [], dim: [], wait: [], user: [], bad: [] };
      at.forEach((st) => {
        const built = box.s <= st.upto;
        const soon = list(st.soon).includes(k);
        Object.keys(want).forEach((c) => want[c].push(false));
        const i = want.ghost.length - 1;
        if (soon) want.soon[i] = true;
        else if (!built) want[st.later === "hide" ? "hide" : "ghost"][i] = true;
        if (built && isFresh(st, k)) want.fresh[i] = true;
        if (built && list(st.hot).includes(k)) want.hot[i] = true;
        if (built && list(st.dim).includes(k)) want.dim[i] = true;
        const m = (st.mark || {})[k];
        if (built && m && want[m]) want[m][i] = true;
      });
      return Object.entries(want).map(([c, on]) => ranges(on, c)).filter(Boolean).join(" ");
    };

    // stagger: boxes built on the same step appear one after another, in step order
    const delay = (b) => {
      if (!opts.stagger) return "";
      const k = at.findIndex((st) => b.s <= st.upto);
      if (k <= 0) return "";
      const prev = at[k - 1].upto;
      const order = [...new Set(BOXES.filter((o) => o.s > prev && o.s <= at[k].upto).map((o) => o.s))].sort((x, y) => x - y);
      return `;--st:${order.indexOf(b.s) * opts.stagger}ms`;
    };
    // the classes an element has on step 0, written into the markup so nothing flashes on entry
    const init = (on) => on.split(" ").filter((t) => /^0(-\d+)?:/.test(t)).map((t) => t.split(":")[1]).join(" ");
    // boxes
    const tagOf = (b) => (tagMode === "chapter" ? STEP_CH(b.s) : b.s);
    const boxes = BOXES.map((b) => {
      const r = g.rect[b.k];
      const on = classesFor(b.k);
      const tag = tagMode ? `<span class="tag">${tagOf(b)}</span>` : "";
      const reveal = opts.reveal ? `data-at="${opts.reveal[b.k] ?? 0}"` : "";
      return `<div class="bx ${init(on)}" data-k="${b.k}" style="left:${r.x}px;top:${r.y}px;width:${r.w}px;height:${r.h}px${delay(b)}" ${on ? `data-on="${on}"` : ""} ${reveal}>
        ${tag}<b>${b.t}</b>${small ? "" : `<small>${b.sub}</small>`}</div>`;
    }).join("");

    // the guide's labelled links: SSE into the process, prompt / HTTP / spans out of it
    let linkLines = "";
    const links = BOXES.filter((b) => b.c === 0 || b.link).map((b) => {
      const r = g.rect[b.k];
      const x1 = b.c === 0 ? r.x + r.w : g.procX + g.procW, x2 = b.c === 0 ? g.procX : r.x;
      const on = classesFor(b.k).split(" ").filter((t) => /:(ghost|hide)$/.test(t)).join(" ");
      const reveal = opts.reveal ? `data-at="${opts.reveal[b.k] ?? 0}"` : "";
      const a = `${on ? `data-on="${on}"` : ""} ${reveal}`;
      linkLines += `<div class="lk ${init(on)}" style="left:${x1}px;top:${r.cy}px;width:${x2 - x1}px" ${a}></div>`;
      return `<div class="lk lt ${init(on)}" style="left:${x1}px;top:${r.cy}px;width:${x2 - x1}px" ${a}><span>${b.link || "SSE"}</span></div>`;
    }).join("");

    // turns: per hop a drawn line, an arrowhead, a packet; a ring on each box it reaches
    let hopSvg = "", pk = "", rings = "", chips = "";
    const showChips = opts.chips !== undefined ? opts.chips : !small;
    turns.forEach((t, ti) => {
      const range = (s) => (t.until !== undefined ? `${s}-${t.until}:go` : `${s}:go`);
      const ring = (j, s, dl) => {
        const { k, flag } = t.p.keys[j];
        const r = g.rect[k];
        return `<div class="ring ${flag}" style="left:${r.x}px;top:${r.y}px;width:${r.w}px;height:${r.h}px;--dl:${dl}ms" data-on="${range(s)}"></div>`;
      };
      rings += ring(0, t.at, t.delay);
      for (let j = 0; j < t.hops; j++) {
        const d = rounded(route(g, t.p.keys[j].k, t.p.keys[j + 1].k));
        const s = t.perHop ? t.at + j : t.at;
        const dl = t.delay + (t.perHop ? 0 : j * t.ms);
        const v = `--dl:${dl}ms;--ms:${t.ms}ms`;
        hopSvg += `<path class="hop" pathLength="1" d="${d}" style="${v}" data-on="${range(s)}"/>`;
        hopSvg += `<path class="hop-end" d="${d}" style="${v}" data-on="${range(s)}" marker-end="url(#arch-ah-accent)"/>`;
        pk += `<div class="pk" style="offset-path:path('${d}');${v}" data-on="${range(s)}"></div>`;
        rings += ring(j + 1, s, dl + t.ms);
      }
      if (showChips && (t.p.label || t.p.end) && t.chips !== false) {
        const parts = [];
        t.p.keys.forEach(({ k }, j) => {
          const s = t.perHop ? t.at + Math.max(0, j - 1) : t.at;
          const dl = t.delay + (t.perHop ? (j ? t.ms : 0) : j * t.ms);
          if (j) parts.push(`<em style="--dl:${dl}ms" data-on="${range(s)}">→</em>`);
          parts.push(`<b style="--dl:${dl}ms" data-on="${range(s)}">${BOX[k].t}</b>`);
        });
        const s = t.last, dl = t.delay + (t.perHop ? t.ms : t.hops * t.ms);
        if (t.p.end) parts.push(`<span class="end" style="--dl:${dl}ms" data-on="${range(s)}">↺ ${esc(t.p.end)}</span>`);
        chips += `<div class="apath" style="top:${g.H + 26}px" data-on="${range(t.at)}"><span class="lbl">${esc(t.p.label)}</span>${parts.join("")}</div>`;
      }
      void ti;
    });
    const H = g.H + (chips ? 92 : 0);

    // size and position: the style's width sets the scale
    const style = opts.style || "left:140px;top:262px;width:1600px";
    const wm = /(?:^|;)\s*width:\s*([\d.]+)px/.exec(style);
    const s = wm ? +wm[1] / W : opts.scale || 1;
    const outer = `${style};${wm ? "" : `width:${W * s}px;`}height:${H * s}px`;

    return `<div class="arch ${small ? "sm" : ""} ${opts.cls || ""}" id="${id}" style="${outer}" ${opts.attrs || ""}>
      <div class="arch-cv" style="width:${W}px;height:${H}px;transform:scale(${s})">
        <div class="aproc" style="left:${g.procX}px;top:0;width:${g.procW}px;height:${g.procH}px"><span class="lbl">one BAML process</span></div>
        ${linkLines}
        <svg class="ahops" viewBox="0 0 ${W} ${H}" width="${W}" height="${H}">${hopSvg}</svg>
        ${links}${boxes}${rings}${pk}${chips}
      </div></div>`;
  };

  // ---- the prompt slide, and the corner copy
  const copyBtn = (text, cls = "") => `<button type="button" class="p-copy ${cls}" data-copy="${esc(text)}">copy</button>`;

  // Deck.prompt(n, { text, look, part: [1, 2], id, section, notes })
  Deck.prompt = (n, { text, look = "", part = null, id, section, notes = [] } = {}) => {
    const c = CH[n] || { section: "loop" };
    const pid = id || `ch${n}-prompt${part ? "-" + part[0] : ""}`;
    Deck.add({
      id: pid,
      section: section || c.section,
      kind: "kit-prompt",
      notes: notes.length ? notes : [`Read the prompt out, then give people time to paste it. ${c.anchor ? `Guide: <a href="#${c.anchor}">#${c.anchor}</a>.` : ""}`],
      html: `
        <div class="kicker">Chapter ${n}</div>
        <div class="pp">
          <div class="pl">In the app${part ? `<span class="of">${part[0]} of ${part[1]}</span>` : ""}</div>
          <div class="pb"><span class="bubble user">${esc(text)}</span></div>
          ${copyBtn(text)}
          ${look ? `<div class="look">${look}</div>` : ""}
        </div>`,
    });
  };
  // Deck.promptCorner(text, { style, n }) -> HTML: the same bubble, small, for the slides that follow
  Deck.promptCorner = (text, { style = "right:56px;bottom:48px" } = {}) =>
    `<div class="pcorner" style="${style}"><div class="pl">In the app ${copyBtn(text, "sm")}</div><span class="bubble user">${esc(text)}</span></div>`;

  // ---- the coding-agent prompt: what to tell Claude Code (or Codex) to build each chapter
  const BUILD = {
    3: "make respond() answer with a model through an AI function, then give it an HTTP tool so it can look things up",
    4: "replace built-in agent mode with our own loop. The model returns a union of actions (HttpRequest | Reply), and we run each one and loop",
    5: "code mode. The model returns a whole BAML program (RunCode), and we compile and run it in a sandbox with a timeout",
    6: "trace run_code as a span, tag every turn with its chat id, and send the traces to Boundary Cloud",
    7: "let the agent save code it wrote as a tool in agent_tools/, and list the saved tools in every prompt",
    8: "stop listing every tool in the prompt. Give the agent search and describe so it looks tools up",
    9: "build a dashboard of chats, turns and code runs from baml query",
    10: "save each chat to .data/chats/<id>.json with defer, and load chats back after a restart",
    11: "when a saved tool fails, give the model the error so it fixes the tool and retries",
    12: "let me mark a tool \"ask me first\". Pause before running code that calls it, save the loop, and resume when I approve or deny",
    13: "add host.secret(name). Pause for a password box when a key is missing, keep values in .data/secrets.json, never in the prompt",
    14: "give the agent a MEMORY.md it can update, and put it in every prompt",
    15: "set distinct_id and metadata on each turn's trace context, and add a funnel to the dashboard",
  };
  // the slide each build prompt goes in front of
  const BUILD_BEFORE = { "ch3-ai": 3 };
  for (const n of Object.keys(BUILD)) if (n > 3) BUILD_BEFORE[`ch${n}-run`] = +n;
  Deck.buildText = (n) => {
    const c = CH[n];
    return `Build chapter ${n}, "${c.title}", from page/workshop.src.html#${c.anchor}: ${BUILD[n]}. Use the baml-core skill.`;
  };
  Deck.build = (n) => {
    const c = CH[n], text = Deck.buildText(n), tag = c.tags[c.tags.length - 1];
    // where the chapter starts: the tag just before its first one (chapter 3 builds step-2 and step-3 on step-1)
    const from = `step-${+c.tags[0].split("-")[1] - 1}`;
    const co = `git checkout ${from}`;
    Deck.add({
      id: `ch${n}-build`,
      section: c.section,
      kind: "kit-prompt kit-build",
      notes: [`Building it yourself? First check out <code>${from}</code>, where this chapter starts, then paste the prompt into Claude Code or Codex in your clone of the repo. It reads the chapter in the guide and writes the code. Short on time: check out <code>${tag}</code> instead, on the next slide.`],
      html: `
        <div class="kicker">Chapter ${n}</div>
        <div class="pp">
          <div class="pl"><span class="stp">1</span>Start from ${from}</div>
          <div class="co"><div class="cc"><span class="gt">$</span>${co}</div>${copyBtn(co, "sm")}</div>
          <div class="pl"><span class="stp">2</span>Tell Claude Code</div>
          <div class="pb"><div class="cc"><span class="gt">&gt;</span>${esc(text)}</div></div>
          ${copyBtn(text)}
          <div class="look">Or skip it: <code>git checkout ${tag}</code></div>
        </div>`,
    });
  };
  const addSlide = Deck.add;
  Deck.add = (s) => {
    if (BUILD_BEFORE[s.id]) Deck.build(BUILD_BEFORE[s.id]);
    addSlide(s);
  };

  // a click on [data-copy] copies its text; the engine ignores clicks on buttons, so the slide stays
  document.addEventListener("click", (e) => {
    const b = e.target.closest("[data-copy]");
    if (!b) return;
    const text = b.dataset.copy;
    const done = () => { b.textContent = "copied"; b.classList.add("ok"); setTimeout(() => { b.textContent = "copy"; b.classList.remove("ok"); }, 1600); };
    const fallback = () => {
      const ta = document.createElement("textarea");
      ta.value = text; ta.style.cssText = "position:fixed;opacity:0";
      document.body.append(ta); ta.select();
      try { document.execCommand("copy"); done(); } catch { /* nothing to do */ }
      ta.remove();
    };
    if (navigator.clipboard && window.isSecureContext) navigator.clipboard.writeText(text).then(done, fallback);
    else fallback();
    b.blur();
  });

  // ---- chapter slides
  // Deck.chapter(n, notes, { id, section, title })
  Deck.chapter = (n, notes = [], { id, section, title } = {}) => {
    const c = CH[n];
    Deck.title(id || `ch${n}`, section || c.section, `Chapter ${n}`, title || c.title, notes);
  };
  // Deck.problem(n, text, notes, { id, section })
  Deck.problem = (n, text, notes = [], { id, section } = {}) => {
    const c = CH[n];
    Deck.add({
      id: id || `ch${n}-problem`, section: section || c.section, kind: "statement kit-problem", notes,
      html: `<div class="kicker">Chapter ${n} · The problem</div><h2>${text}</h2>`,
    });
  };
  // Deck.checkpoint(n, text, notes, { id, section, rung, done, sub })
  Deck.checkpoint = (n, text, notes = [], { id, section, rung, done, sub = "Questions?" } = {}) => {
    const c = CH[n];
    const r = rung !== undefined ? rung : c.rung;
    const d = done || reached(n).filter((x) => x !== r);
    const strict = r === "strict";
    Deck.add({
      id: id || `ch${n}-check`, section: section || c.section, kind: "statement kit-check", notes,
      html: `<div class="kicker">Chapter ${n} · Checkpoint</div><h2>${text}</h2>${sub ? `<div class="sub">${sub}</div>` : ""}
        <div class="kc-lad">${strict ? `<span class="chip strict">guardrails: strict</span>` : ""}
          ${Deck.ladder({ small: true, cur: typeof r === "number" ? r : null, done: d, style: "position:relative" })}</div>`,
    });
  };
  // Deck.checkout(n, lines, { style, size, tag }) -> a terminal that checks out the chapter's last tag, then `lines`
  Deck.checkout = (n, lines = [], { style = "left:140px;top:300px;width:1640px;position:absolute", size = 30, tag } = {}) => {
    const c = CH[n];
    const t = tag || c.tags[c.tags.length - 1];
    return Deck.term(t, [`$ git checkout ${t}`, ...lines], { style, size });
  };

  // ---- styles and the arrowhead, once
  const css = `
  .arch{position:absolute}
  .arch-cv{position:absolute;left:0;top:0;transform-origin:0 0}
  .aproc{position:absolute;border:2.4px dashed var(--edge);border-radius:22px}
  .aproc>.lbl{position:absolute;left:24px;top:18px;font-size:20px}
  .bx{position:absolute;border:2.4px solid var(--node);border-radius:14px;background:var(--bg);box-shadow:var(--shadow);
    padding:0 18px;display:flex;flex-direction:column;justify-content:center;
    transition:background .35s var(--ease),border-color .35s var(--ease),opacity .45s var(--ease),box-shadow .35s var(--ease)}
  .bx b{display:block;font:500 27px/1.2 var(--sans);color:var(--ink);white-space:nowrap}
  .bx small{display:block;margin-top:3px;font:400 20px/1.3 var(--sans);color:var(--muted);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .arch.sm .bx b{font-size:34px}
  .arch.sm .bx .tag{top:50%;font-size:20px;line-height:30px;min-width:34px;margin-top:-15px}
  .bx .tag{position:absolute;right:12px;top:10px;min-width:30px;padding:0 8px;font:500 17px/28px var(--sans);text-align:center;
    color:var(--muted);background:var(--raised);border-radius:999px;font-variant-numeric:tabular-nums}
  .bx:not(.hide):not(.ghost){transition-delay:var(--st,0ms)}
  .bx.ghost{opacity:.16;box-shadow:none}
  .bx.hide{opacity:0}
  .bx.dim{opacity:.3}
  .bx.fresh{background:var(--lime);border-color:var(--lime-b)}
  .bx.fresh b{color:var(--lime-t)}
  .bx.fresh small{color:var(--lime-t)}
  .bx.fresh .tag{background:var(--bg);color:var(--lime-t)}
  .bx.hot{border-color:var(--accent)}
  .bx.hot.fresh{border-color:var(--lime-b)}
  .bx.wait{background:var(--yellow);border-color:var(--yellow-b)}
  .bx.wait b,.bx.wait small{color:var(--yellow-t)}
  .bx.user{background:var(--blue);border-color:var(--blue-b)}
  .bx.user b,.bx.user small{color:var(--blue-t)}
  .bx.bad{border-color:var(--bad)}
  .bx.soon{opacity:1;background:var(--bg);border:2.4px dashed var(--accent);box-shadow:none;animation:arch-soon 1.8s var(--ease) infinite}
  .bx.soon b{color:var(--accent)}
  .bx.soon small,.bx.soon .tag{opacity:.6}
  @keyframes arch-soon{0%,100%{box-shadow:0 0 0 0 var(--accent-soft)}50%{box-shadow:0 0 0 12px var(--accent-soft)}}
  .lk{position:absolute;height:0;border-top:2.4px solid var(--edge);transition:opacity .45s var(--ease)}
  .lk.lt{border-top-color:transparent}
  .lk span{position:absolute;left:50%;top:0;transform:translate(-50%,-50%);font:400 20px/1 var(--sans);color:var(--muted);background:var(--bg);padding:4px 7px;border-radius:6px}
  .arch.sm .lk span{font-size:21px}
  .arch.sm .aproc>.lbl{top:18px;font-size:19px}
  .lk.ghost{opacity:.16}.lk.hide{opacity:0}
  svg.ahops{position:absolute;left:0;top:0;overflow:visible;pointer-events:none}
  svg.ahops .hop{fill:none;stroke:var(--accent);stroke-width:3.4px;stroke-linecap:round;stroke-linejoin:round;stroke-dasharray:1;stroke-dashoffset:1;opacity:0}
  svg.ahops .hop.go{opacity:1;stroke-dashoffset:0;transition:stroke-dashoffset var(--ms) var(--ease) var(--dl),opacity 0s linear var(--dl)}
  svg.ahops .hop-end{fill:none;stroke:transparent;stroke-width:3.4px;opacity:0}
  svg.ahops .hop-end.go{opacity:1;transition:opacity .2s var(--ease) calc(var(--dl) + var(--ms) * .85)}
  .arch .pk{position:absolute;left:0;top:0;width:24px;height:24px;border-radius:50%;background:var(--accent);
    box-shadow:0 0 0 7px var(--accent-soft);offset-rotate:0deg;offset-distance:0%;opacity:0;pointer-events:none}
  .arch .pk.go{animation:arch-pk var(--ms) var(--ease) var(--dl) both}
  @keyframes arch-pk{0%{offset-distance:0%;opacity:0}12%{opacity:1}88%{opacity:1}100%{offset-distance:100%;opacity:0}}
  .arch .ring{position:absolute;border-radius:14px;border:3px solid var(--accent);box-shadow:0 0 0 7px var(--accent-soft);
    opacity:0;pointer-events:none;mix-blend-mode:multiply}
  .arch .ring.go{opacity:1;transition:opacity .25s var(--ease) var(--dl)}
  .arch .ring.ok{border-color:var(--lime-b);background:var(--lime);box-shadow:0 0 0 7px var(--lime)}
  .arch .ring.bad{border-color:var(--bad);box-shadow:0 0 0 7px #F8DDD8}
  .arch .ring.bad.go{animation:arch-bad .9s var(--ease) var(--dl) 2 both}
  @keyframes arch-bad{0%{background:transparent}40%{background:#F8DDD8}100%{background:transparent}}
  .arch .apath{position:absolute;left:0;right:0;display:flex;flex-wrap:wrap;align-items:center;gap:10px;font:400 22px/1.3 var(--sans);color:var(--muted);opacity:0}
  .arch .apath.go{opacity:1}
  .arch .apath .lbl{font-size:20px;margin-right:6px}
  .arch .apath b{font:500 21px/1 var(--sans);color:var(--accent);border:2px solid var(--accent);background:var(--bg);border-radius:999px;padding:8px 16px}
  .arch .apath em{font-style:normal;color:var(--edge)}
  .arch .apath>b,.arch .apath>em,.arch .apath>.end{opacity:0}
  .arch .apath>.go{opacity:1;transition:opacity .3s var(--ease) var(--dl)}

  /* the prompt slide */
  .kit-prompt .kicker{position:absolute;left:140px;top:110px}
  .kit-prompt .pp{position:absolute;left:140px;right:140px;top:0;bottom:0;display:flex;flex-direction:column;align-items:center;justify-content:center;text-align:center}
  .pp .pl,.pcorner .pl{font:500 24px/1 var(--sans);letter-spacing:.1em;text-transform:uppercase;color:var(--blue-t)}
  .pp .pl .of{margin-left:18px;color:var(--faint)}
  .pp .pb{margin:40px 0 44px}
  .pp .bubble.user{max-width:1400px;font:400 52px/1.32 var(--sans);padding:34px 50px;border-radius:52px 52px 14px 52px;text-align:left}
  .p-copy{font:500 26px/1 var(--sans);padding:16px 34px;border-radius:999px;border:2px solid var(--blue-b);background:var(--bg);color:var(--blue-t);cursor:pointer;transition:background .2s,color .2s}
  .p-copy:hover{background:var(--blue)}
  .p-copy.ok{background:var(--lime);border-color:var(--lime-b);color:var(--lime-t)}
  .p-copy.sm{font-size:19px;padding:6px 14px;margin-left:12px;letter-spacing:0;text-transform:none;vertical-align:middle}
  .pp .look{margin-top:44px;font:400 30px/1.4 var(--sans);color:var(--muted);max-width:1300px}
  .pp .look code{font-size:.92em;color:var(--body);background:var(--code-bg);padding:2px 10px;border-radius:8px}
  .pcorner{position:absolute;z-index:3;max-width:560px;text-align:right}
  .kit-build .pp .pl{color:var(--muted)}
  .kit-build .cc{max-width:1500px;display:flex;gap:22px;text-align:left;font:400 36px/1.45 var(--mono);color:var(--ink);
    background:var(--panel);border:2px solid var(--node);border-radius:16px;padding:32px 42px}
  .kit-build .cc .gt{color:var(--faint)}
  .kit-build .p-copy{border-color:var(--node);color:var(--body)}
  .kit-build .p-copy:hover{background:var(--raised)}
  .kit-build .pl .stp{display:inline-grid;place-items:center;width:38px;height:38px;margin-right:16px;border-radius:999px;
    background:var(--raised);border:1.6px solid var(--node);color:var(--body);letter-spacing:0;vertical-align:middle}
  .kit-build .co{display:flex;align-items:center;gap:20px;margin:26px 0 64px}
  .kit-build .co .cc{padding:20px 36px}
  .kit-build .co .p-copy.sm{margin-left:0}
  .kit-build .pp .pb{margin:26px 0 36px}
  .pcorner .pl{font-size:20px;margin-bottom:10px}
  .pcorner .bubble.user{font-size:24px;padding:12px 20px;border-radius:22px 22px 6px 22px;text-align:left}

  /* the checkpoint slide */
  .kit-check .kc-lad{position:absolute;right:140px;bottom:110px;width:420px;display:flex;flex-direction:column;align-items:flex-end;gap:14px}
  .kit-check .kc-lad .ladder{width:100%}
  .kit-check .chip.strict{background:var(--yellow);border-color:var(--yellow-b);color:var(--yellow-t)}
  .kit-check h2,.kit-problem h2{max-width:1250px}`;
  const st = document.createElement("style");
  st.textContent = css;
  document.head.append(st);
  const defs = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  defs.setAttribute("width", "0"); defs.setAttribute("height", "0");
  defs.style.cssText = "position:absolute;width:0;height:0";
  defs.innerHTML = `<defs>
    <marker id="arch-ah-accent" viewBox="0 0 10 10" refX="7" refY="5" markerWidth="5" markerHeight="5" markerUnits="strokeWidth" orient="auto-start-reverse">
      <path d="M1.5 1.5 L8 5 L1.5 8.5" fill="none" stroke="#6D2EA3" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></marker></defs>`;
  document.body.append(defs);
})();
