// Part B: the BAML primer (OUTLINE P1 to P14), a couple of minutes before chapter 1.
// From the AIE Sydney talk "Why we made a language" (~/projects/aie-sydney2/deck), redrawn in the guide's look.
// Numbers: compile and req/s from aie-sydney2/assets/benchmark-report.md; command output from its captures.js.
(() => {
  const css = `
    <style>
      .pr .kicker{position:absolute;left:140px;top:110px}
      .pr h2{position:absolute;left:140px;top:150px;font-size:76px;line-height:1.1}
      .pr h2.swap{display:grid}
      .pr h2.swap>span{grid-area:1/1}
      .pr .note{position:absolute;font:400 22px/1.3 var(--mono);color:var(--faint)}
    </style>`;

  Deck.title("primer", "primer", "Part B", "BAML in a couple of minutes", [
    "Before we build, a couple of minutes on the language we'll build in. This is the short version of my AI Engineer Sydney talk, \"Why we made a language\".",
  ]);

  // ---- P1, P2: the name ----
  Deck.add({
    id: "baml-name",
    section: "primer",
    kind: "statement pr-name",
    notes: [
      "BAML.",
      "Basically, A Made-up Language.",
    ],
    html: `
      <style>
        .pr-name .nm{font:500 300px/1 var(--serif);color:var(--ink);letter-spacing:-.03em}
        .pr-name .ex{margin-top:56px;font:400 64px/1.2 var(--serif);color:var(--muted)}
        .pr-name .ex b{color:var(--ink);font-weight:600}
      </style>
      <div class="nm">BAML</div>
      <div class="ex" data-at="1"><b>B</b>asically, <b>A</b> <b>M</b>ade-up <b>L</b>anguage</div>`,
  });

  Deck.add({
    id: "baml-for-agents",
    section: "primer",
    kind: "statement pr-agents",
    notes: [
      "More seriously: BAML is the programming language for agents. Agents write it, and agents run in it. Here's why we think agents need a language of their own.",
    ],
    html: `
      <style>.pr-agents img{width:120px;height:auto;align-self:flex-start;margin-bottom:56px}</style>
      <img src="assets/baml-logomark-black.svg" alt="">
      <h2>The programming language<br>for agents</h2>`,
  });

  // ---- P3: languages were designed for people ----
  Deck.add({
    id: "for-humans",
    section: "primer",
    kind: "statement pr-humans",
    notes: [
      "Every language trade-off we know was made for a human author.",
      "Easy to learn, easy to read, easy to hire for. That's why TypeScript and Python win: people already know them.",
    ],
    html: `
      <style>
        .pr-humans .chips{display:flex;gap:18px;margin-top:56px}
        .pr-humans .chip{font-size:32px;padding:16px 28px;background:var(--blue);border-color:var(--blue-b);color:var(--blue-t)}
      </style>
      <h2>Every language before this was built for humans</h2>
      <div class="chips" data-at="1"><span class="chip">easy to learn</span><span class="chip">easy to read</span><span class="chip">easy to hire for</span></div>`,
  });

  // ---- P4: agents write the code now; porting is cheap ----
  const ports = [
    ["Bun", "Zig", "Rust", "535k lines"],
    ["tsc-rs", "TypeScript", "Rust", "2 weeks"],
  ];
  Deck.add({
    id: "agents-write",
    section: "primer",
    kind: "pr ports",
    notes: [
      "But agents write the code now. The cost of a hard language, learning it, reading it, fighting the borrow checker, used to be paid by people. Now \"Claude, please fix\" pays it.",
      "And porting between languages is close to solved. Bun moved its whole runtime from Zig to Rust: about 535 thousand lines, ported by agents.",
      "Theo's TypeScript compiler in Rust, tsc-rs: about two weeks of agent time. A rewrite used to take a team a year. Now it's days to weeks. (Both numbers are from the Sydney talk.)",
    ],
    html: `${css}
      <style>
        .ports .rows{position:absolute;left:140px;right:140px;top:360px}
        .ports .row{display:grid;grid-template-columns:440px 640px 1fr;align-items:center;height:150px;border-top:1.6px solid var(--rule)}
        .ports .row:last-child{border-bottom:1.6px solid var(--rule)}
        .ports .nm{font:500 50px/1 var(--sans);color:var(--ink)}
        .ports .mv{display:flex;align-items:center;gap:22px}
        .ports .mv .node{position:static;padding:12px 22px}
        .ports .mv .node b{font:500 34px/1.1 var(--mono)}
        .ports .mv .node.new b{color:var(--lime-t)}
        .ports .mv svg{width:70px;height:24px;flex:none}
        .ports .mv svg path{fill:none;stroke:var(--edge);stroke-width:2.6px;stroke-linecap:round;stroke-linejoin:round}
        .ports .took{font:500 56px/1 var(--sans);color:var(--ink);text-align:right;font-variant-numeric:tabular-nums}
      </style>
      <div class="kicker">Primer</div>
      <h2>Agents write the code now</h2>
      <div class="rows">
        ${ports.map(([nm, from, to, took], i) => `
          <div class="row" data-at="${i + 1}">
            <div class="nm">${nm}</div>
            <div class="mv"><div class="node"><b>${from}</b></div>
              <svg viewBox="0 0 70 24"><path d="M2 12 H64 M56 5 L65 12 L56 19"/></svg>
              <div class="node ${to === "BAML" ? "new" : ""}"><b>${to}</b></div></div>
            <div class="took">${took}</div>
          </div>`).join("")}
      </div>`,
  });

  // ---- P5: pull requests by language, redrawn from the GitHub chart in the Sydney deck ----
  // Monthly share of pull requests, read off typescript-javascript-rust-prs.webp by eye: approximate.
  const PR = {
    js: [[2015, 20.7], [2015.3, 19.0], [2015.6, 20.2], [2016, 21.2], [2016.5, 22.3], [2017, 22.0], [2017.5, 22.3], [2018, 22.5],
      [2018.5, 22.0], [2019, 21.6], [2019.5, 21.5], [2020, 21.0], [2020.5, 20.6], [2021, 19.4], [2021.5, 19.4], [2022, 18.4],
      [2022.5, 18.3], [2023, 17.8], [2023.5, 17.3], [2024, 16.2], [2024.5, 15.2], [2025, 14.3], [2025.5, 13.8], [2025.8, 12.1],
      [2026, 11.0], [2026.2, 11.7], [2026.4, 9.3], [2026.6, 9.1], [2026.75, 10.3], [2026.85, 8.5]],
    ts: [[2015, 0.15], [2016, 0.3], [2016.5, 0.8], [2017, 1.3], [2017.5, 2.0], [2018, 2.8], [2018.5, 3.6], [2019, 4.1], [2019.5, 4.9],
      [2020, 5.6], [2020.5, 6.3], [2021, 7.6], [2021.5, 8.8], [2022, 10.0], [2022.5, 11.2], [2023, 12.1], [2023.5, 13.5], [2024, 14.0],
      [2024.5, 15.3], [2025, 15.9], [2025.4, 18.2], [2025.6, 20.1], [2025.75, 18.2], [2026.1, 21.6], [2026.25, 22.4], [2026.5, 27.0],
      [2026.68, 25.4], [2026.77, 26.9], [2026.85, 25.4]],
    rust: [[2015, 0.7], [2015.5, 0.5], [2016, 0.45], [2017, 0.5], [2018, 0.7], [2019, 0.9], [2020, 1.3], [2021, 1.5], [2022, 1.8],
      [2023, 2.2], [2024, 2.5], [2025, 2.8], [2025.5, 2.8], [2025.8, 3.0], [2026, 3.5], [2026.38, 3.5], [2026.52, 6.7], [2026.65, 6.0],
      [2026.85, 10.2]],
  };
  const CX0 = 300, CX1 = 1560, CY0 = 930, CY1 = 330; // plot box: 2015..2027 across, 0..30% up
  const px = (yr) => CX0 + ((yr - 2015) / 12) * (CX1 - CX0);
  const py = (pc) => CY0 - (pc / 30) * (CY0 - CY1);
  // a smooth line through the points (Catmull-Rom as cubic Beziers)
  const smooth = (pts) => {
    const p = pts.map(([x, y]) => [px(x), py(y)]);
    let d = `M${p[0][0].toFixed(1)} ${p[0][1].toFixed(1)}`;
    for (let i = 0; i < p.length - 1; i++) {
      const a = p[i - 1] || p[i], b = p[i], c = p[i + 1], e = p[i + 2] || c;
      const c1 = [b[0] + (c[0] - a[0]) / 6, b[1] + (c[1] - a[1]) / 6], c2 = [c[0] - (e[0] - b[0]) / 6, c[1] - (e[1] - b[1]) / 6];
      d += ` C${c1[0].toFixed(1)} ${c1[1].toFixed(1)} ${c2[0].toFixed(1)} ${c2[1].toFixed(1)} ${c[0].toFixed(1)} ${c[1].toFixed(1)}`;
    }
    return d;
  };
  const end = (k) => PR[k][PR[k].length - 1];
  Deck.add({
    id: "rust-prs",
    section: "primer",
    kind: "pr prs",
    notes: [
      "Here are pull requests on GitHub, by language, as a share of all pull requests each month. TypeScript took over from JavaScript over ten years.",
      "And look at Rust this year. It went from about 3% to about 10% in a few months. Everyone is moving to Rust. (Redrawn from the GitHub chart in the Sydney deck; values read off it by eye.)",
    ],
    html: `${css}
      <style>
        .prs svg.chart{position:absolute;inset:0;width:100%;height:100%;overflow:visible}
        .prs .grid line{stroke:var(--rule);stroke-width:1.6px}
        .prs .ax text{font:400 22px var(--mono);fill:var(--faint);font-variant-numeric:tabular-nums}
        .prs .ln{fill:none;stroke-width:4px;stroke-linecap:round;stroke-linejoin:round;stroke-dasharray:1;stroke-dashoffset:1;transition:stroke-dashoffset 1.1s var(--ease)}
        .prs .ln.drawn{stroke-dashoffset:0}
        .prs .ln.js{stroke:var(--edge)}
        .prs .ln.ts{stroke:var(--muted)}
        .prs .ln.rust{stroke:var(--accent);stroke-width:6px}
        .prs .lab{font:500 30px var(--sans);fill:var(--muted)}
        .prs .lab.rust{fill:var(--accent);font-size:36px}
        .prs .lab-g{opacity:0;transition:opacity .45s var(--ease) .8s}
        .prs .lab-g.drawn{opacity:1}
        .prs .src{left:140px;top:1000px}
      </style>
      <div class="kicker">Primer</div>
      <h2>So everyone is moving to Rust</h2>
      <svg class="chart" viewBox="0 0 1920 1080">
        <g class="grid">${[0, 10, 20, 30].map((v) => `<line x1="${CX0}" x2="${CX1}" y1="${py(v)}" y2="${py(v)}"/>`).join("")}</g>
        <g class="ax">
          ${[0, 10, 20, 30].map((v) => `<text x="${CX0 - 20}" y="${py(v) + 8}" text-anchor="end">${v}%</text>`).join("")}
          ${[2015, 2017, 2019, 2021, 2023, 2025].map((y) => `<text x="${px(y)}" y="${CY0 + 44}" text-anchor="middle">${y}</text>`).join("")}
        </g>
        <path class="ln js" pathLength="1" d="${smooth(PR.js)}" data-on="0:drawn"/>
        <path class="ln ts" pathLength="1" d="${smooth(PR.ts)}" data-on="0:drawn"/>
        <path class="ln rust" pathLength="1" d="${smooth(PR.rust)}" data-on="1:drawn"/>
        <g class="lab-g" data-on="0:drawn">
          <text class="lab" x="${px(end("ts")[0]) + 24}" y="${py(end("ts")[1]) + 10}">TypeScript</text>
          <text class="lab" x="${px(end("js")[0]) + 24}" y="${py(end("js")[1]) + 36}">JavaScript</text>
        </g>
        <g class="lab-g" data-on="1:drawn">
          <text class="lab rust" x="${px(end("rust")[0]) + 24}" y="${py(end("rust")[1]) - 8}">Rust</text>
        </g>
      </svg>
      <span class="src">GitHub pull requests by language, share per month</span>`,
  });

  // ---- P6: why Rust; TypeScript's non-goal ----
  Deck.add({
    id: "rust-why",
    section: "primer",
    kind: "pr why",
    notes: [
      "Why Rust? Three properties. One: it's fast. Everything ported to Rust gets faster. The TypeScript type checker in Rust, tsc-rs: 7.25 seconds against tsc 6's 62.63, on a full check of five projects. About 8.6 times faster. (From Theo's tsc-rs announcement.)",
      "Two: it catches bugs at compile time. The borrow checker guarantees memory safety, and the type system is sound: if it type-checks, it can't blow up on a type error at runtime.",
      "Three: one toolchain, one way to do things. cargo builds, tests, lints and publishes. Compare TypeScript: four bundlers, five test runners, four linters, four package managers.",
    ],
    html: `${css}
      <style>
        .why .grid{position:absolute;left:140px;right:140px;top:200px;bottom:150px;display:grid;grid-template-columns:repeat(3,1fr);gap:28px}
        .why .col{display:flex;flex-direction:column;gap:44px}
        .why h3{font-size:76px;line-height:1.05}
        .why .fig{flex:1;background:var(--panel);border-radius:20px;padding:40px;display:flex;flex-direction:column;justify-content:center;gap:18px}
        .why .mini{border:2.4px solid var(--node);border-radius:14px;background:var(--bg);padding:16px 22px;font:500 28px/1.2 var(--mono);color:var(--ink);box-shadow:var(--shadow)}
        .why .bars{display:flex;flex-direction:column;gap:30px}
        .why .bar-l{display:flex;justify-content:space-between;font:500 26px/1 var(--mono);color:var(--muted);margin-bottom:12px;font-variant-numeric:tabular-nums}
        .why .bar-l b{color:var(--ink);font-weight:500}
        .why .bar{height:34px;border-radius:8px;background:var(--node)}
        .why .bar.fast{background:var(--lime);border:2px solid var(--lime-b)}
      </style>
      <div class="grid">
        <div class="col"><h3>Fast.</h3>
          <div class="fig bars">
            <div><div class="bar-l mono"><span>tsc 6</span><b>62.63 s</b></div><div class="bar" style="width:100%"></div></div>
            <div><div class="bar-l mono"><span>tsc-rs</span><b>7.25 s</b></div><div class="bar fast" style="width:11.6%"></div></div>
          </div></div>
        <div class="col" data-at="1"><h3>Safe.</h3>
          <div class="fig"><div class="mini">borrow checker</div><div class="mini">sound types</div></div></div>
        <div class="col" data-at="2"><h3>One toolchain.</h3>
          <div class="fig"><div class="mini">cargo build</div><div class="mini">cargo test</div><div class="mini">cargo clippy</div><div class="mini">cargo publish</div></div></div>
      </div>`,
  });

  Deck.add({
    id: "ts-not-sound",
    section: "primer",
    kind: "pr nongoal",
    notes: [
      "This gets interesting next to TypeScript. TypeScript publishes its design goals, and the page has a list of non-goals: things they decided not to do.",
      "Number three: a sound or provably correct type system. They'd rather balance correctness against productivity. Human productivity. But agents write the code now, so that trade is backwards. (Item 3 is our paraphrase; the link is the real page.)",
    ],
    html: `${css}
      <style>
        .nongoal .page{position:absolute;left:140px;right:140px;top:300px;height:640px;padding:40px 56px}
        .nongoal .page .lbl{display:block;margin-bottom:22px}
        .nongoal .it{display:flex;align-items:center;gap:26px;height:70px}
        .nongoal .it .n{width:40px;text-align:right;font:500 28px/1 var(--mono);color:var(--faint);font-variant-numeric:tabular-nums}
        .nongoal .it .b{height:22px;border-radius:8px;background:var(--rule)}
        .nongoal .it .t{display:none;font:500 40px/1 var(--sans);color:var(--ink);padding:14px 22px;margin-left:-22px;border-radius:10px;transition:background .35s var(--ease)}
        .nongoal .it.three .b{display:none}
        .nongoal .it.three .t{display:block}
        .nongoal .it.three .t.hl{background:var(--yellow);box-shadow:inset 0 0 0 2px var(--yellow-b);color:var(--yellow-t)}
        .nongoal .src{left:140px;top:962px}
      </style>
      <div class="kicker">Primer</div>
      <h2>TypeScript traded soundness for humans</h2>
      <div class="page panel">
        <span class="lbl">TypeScript design goals · non-goals</span>
        ${[62, 74, 0, 68, 58, 80, 66].map((w, i) => `<div class="it ${i === 2 ? "three" : ""}"><span class="n">${i + 1}</span>
          ${i === 2 ? '<span class="t" data-on="1:hl">A sound type system</span>' : `<span class="b" style="width:${w}%"></span>`}</div>`).join("")}
      </div>
      <a class="src" href="https://github.com/microsoft/TypeScript/wiki/TypeScript-Design-Goals#non-goals" target="_blank">github.com/microsoft/TypeScript/wiki/TypeScript-Design-Goals</a>`,
  });

  // ---- P7: but slow to compile (tool-pile two slides later shows where tools stop at publish) ----
  Deck.add({
    id: "rust-slow",
    section: "primer",
    kind: "pr slow",
    notes: [
      "But Rust has a catch when an agent does the work: it runs fast, but compiles slowly. A release build of a small service: almost five minutes. Every change, every agent. (4m 51s is the build shown in the Sydney talk; re-measure before quoting.)",
      "And it eats disk: every agent worktree gets its own target folder. Our team competes on who frees the most with one cargo clean. Kai won: 965 gigabytes.",
    ],
    html: `${css}
      <style>
        .slow .stats{position:absolute;left:140px;right:140px;top:360px;display:grid;grid-template-columns:1fr 1fr;gap:28px}
        .slow .stat{border:1.6px solid var(--rule);border-radius:20px;padding:44px 52px 48px;background:var(--bg)}
        .slow .stat .k{font:500 24px/1 var(--sans);letter-spacing:.08em;text-transform:uppercase;color:var(--faint)}
        .slow .stat .v{font:500 170px/1 var(--sans);color:var(--ink);margin-top:34px;font-variant-numeric:tabular-nums;letter-spacing:-.03em}
      </style>
      <div class="kicker">Primer</div>
      <h2>But Rust is slow to compile.</h2>
      <div class="stats">
        <div class="stat"><div class="k">Release build</div><div class="v">4m 51s</div></div>
        <div class="stat" data-at="1"><div class="k">One cargo clean</div><div class="v">965 GiB</div></div>
      </div>`,
  });

  // ---- P8: the loop every agent runs ----
  const WX = 960, WY = 625, WR = 285;
  const loop = ["build", "test", "CI", "deploy", "observe", "query"];
  const at = (i, r = WR) => { const a = (-90 + i * 60) * Math.PI / 180; return [WX + Math.cos(a) * r, WY + Math.sin(a) * r]; };
  const arc = (i) => { // from stage i to i+1, clockwise, leaving room for the nodes
    const a0 = (-90 + i * 60 + 17) * Math.PI / 180, a1 = (-90 + (i + 1) * 60 - 17) * Math.PI / 180;
    const p = (a) => [(WX + Math.cos(a) * WR).toFixed(1), (WY + Math.sin(a) * WR).toFixed(1)];
    return `M${p(a0).join(" ")} A${WR} ${WR} 0 0 1 ${p(a1).join(" ")}`;
  };
  Deck.add({
    id: "agent-loop",
    section: "primer",
    kind: "pr loop",
    notes: [
      "So what does an agent do to ship code? It goes round this loop. It builds, runs the tests, runs CI, deploys. Then it watches production, queries what happened, and goes round again for the next change.",
      "And an agent goes round a hundred times a day. Every lap goes through the language and its tools. If they're slow, or stop at publish, the agent is slow.",
    ],
    html: `${css}
      <style>
        .loop svg.edges path{marker-end:url(#pr-arr)}
        .loop .node{width:210px;text-align:center;margin:-38px 0 0 -105px;padding:16px 10px}
        .loop .node b{font-size:32px}
        .loop .node[data-at]{transition-duration:.45s}
        .loop .laps{position:absolute;left:${WX - 200}px;top:${WY - 40}px;width:400px;text-align:center;font:500 44px/1.2 var(--sans);color:var(--accent)}
        .loop .orbit{position:absolute;left:${WX}px;top:${WY}px;width:0;height:0;opacity:0}
        .loop .orbit .packet{left:0;top:${-WR}px;opacity:1}
        .loop .orbit.go{opacity:1;animation:pr-orbit 6s linear infinite}
        @keyframes pr-orbit{to{transform:rotate(360deg)}}
      </style>
      <div class="kicker">Primer</div>
      <h2>The loop every agent runs</h2>
      <svg class="edges" viewBox="0 0 1920 1080">
        <defs><marker id="pr-arr" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="5" markerHeight="5" orient="auto-start-reverse">
          <path d="M1 1 L9 5 L1 9" fill="none" stroke="#BDBDBB" stroke-width="1.6" style="marker-end:none"/></marker></defs>
        ${loop.map((_, i) => `<path d="${arc(i)}"/>`).join("")}
      </svg>
      <div class="orbit" data-on="1:go"><div class="packet"></div></div>
      ${loop.map((s, i) => { const [x, y] = at(i); return `<div class="node" style="left:${x}px;top:${y}px;transition-delay:${i * 0.12}s" data-at="0"><b>${s}</b></div>`; }).join("")}
      <div class="laps" data-at="1">100 laps a day</div>`,
  });

  // ---- P9: the tool-pile table, then BAML's row ----
  const COLS = ["build", "test", "lint", "publish", "cache", "deploy", "observe", "query"];
  const ROWS = [
    { name: "TypeScript", year: "2012", tall: true, cells: [["tsc", "babel", "esbuild", "webpack"], ["jest", "vitest", "mocha", "ava", "ts-jest"], ["eslint", "oxlint", "biome", "tslint"], ["npm", "pnpm", "yarn", "jsr"]] },
    { name: "Rust", year: "2015", tall: true, cells: ["cargo build", "cargo test", "clippy", "cargo publish",
      ["sccache", "mbx", "blaze", "gha cache"], ["docker image", "k8s", "terraform", "helm"], ["OTEL", "Datadog", "Prometheus", "Grafana", "Langfuse"], ["LogQL", "Datadog MCP", "PromQL", "dashboards"]] },
    { name: "uv / Bun", year: "2022–24", cells: ["bun build", "bun test", "bun lint", "bun publish", null, "docker image"] },
    { name: "BAML", year: "now", baml: true, cells: ["baml check", "baml test", "codequality", "baml pack", "0.63 s build", "one binary", "built in", "baml query"] },
  ];
  Deck.add({
    id: "tool-pile",
    section: "primer",
    kind: "pr pile",
    notes: [
      "Here's the loop as a table: one column per stage. TypeScript: a pile of tools at every step. Four bundlers, five test runners, four linters, four package managers. Pick one of each, configure them, and hope they work together.",
      "Rust: one tool per job, up to publish. After publish it looks like TypeScript again: four ways to cache CI builds, a deploy stack, five observability vendors, four query languages.",
      "uv and Bun are copying Rust's single toolchain for Python and Node. They also stop at publish, plus a Docker image. (Check that bun lint exists before you say it out loud.)",
      "BAML goes all the way across. Build, test, lint, publish like Rust. Then builds fast enough that there's nothing to cache, one binary to deploy, tracing built into the runtime, and baml query to read it back. And since these tools share one compiler and runtime, they can do things separate tools can't.",
    ],
    html: `${css}
      <style>
        .pile .tab{position:absolute;left:140px;right:140px;top:280px}
        .pile .after{position:absolute;left:${216 + 4 * 170 + 24 - 12}px;right:28px;top:-14px;bottom:-14px;background:var(--panel);border-radius:16px}
        .pile .tr{position:relative;display:grid;grid-template-columns:216px repeat(4,170px) 24px repeat(4,170px);align-items:center;border-bottom:1.6px solid var(--rule)}
        .pile .tr.hd{border-bottom-color:var(--node);height:56px}
        .pile .tr.hd span{font:500 18px/1 var(--sans);letter-spacing:.08em;text-transform:uppercase;color:var(--faint);text-align:center}
        .pile .tr.tall{height:212px}
        .pile .tr.short{height:84px}
        .pile .rn b{display:block;font:500 32px/1.1 var(--sans);color:var(--ink)}
        .pile .rn small{display:block;margin-top:4px;font:400 20px/1 var(--mono);color:var(--faint)}
        .pile .cell{display:flex;flex-direction:column;align-items:center;gap:6px;padding:0 6px}
        .pile .chip{font:500 17px/1 var(--mono);padding:7px 12px;white-space:nowrap}
        .pile .one{width:100%;text-align:center;padding:14px 6px;border-radius:10px;border:1.6px solid var(--node);background:var(--bg);font:500 18px/1.1 var(--mono);color:var(--ink);white-space:nowrap}
        .pile .baml .one{background:var(--lime);border-color:var(--lime-b);color:var(--lime-t)}
        .pile .baml .rn b{color:var(--lime-t)}
        .pile .tr.baml{border-bottom:none}
      </style>
      <div class="kicker">Primer</div>
      <h2>One toolchain, all the way across</h2>
      <div class="tab">
        <div class="after"></div>
        <div class="tr hd"><span></span>${COLS.map((c, j) => `${j === 4 ? "<span></span>" : ""}<span>${c}</span>`).join("")}</div>
        ${ROWS.map((r, i) => `
          <div class="tr ${r.tall ? "tall" : "short"} ${r.baml ? "baml" : ""}" data-at="${i}">
            <div class="rn"><b>${r.name}</b><small>${r.year}</small></div>
            ${COLS.map((_, j) => {
              const c = r.cells[j];
              const inner = c == null ? "" : Array.isArray(c) ? c.map((t) => `<span class="chip">${t}</span>`).join("") : `<div class="one">${c}</div>`;
              return `${j === 4 ? "<span></span>" : ""}<div class="cell">${inner}</div>`;
            }).join("")}
          </div>`).join("")}
      </div>`,
  });

  // ---- P10: a small snippet ----
  Deck.add({
    id: "baml-snippet",
    section: "primer",
    kind: "pr snip",
    notes: [
      "So here's BAML. Classes, a union type, a function, backtick strings with interpolation. If you can read TypeScript you can read this, and so can every model. This is a cut-down version of the agent's history from chapter 4.",
      "But it's strict like Rust. A match has to cover every case of the union.",
      "Delete one arm and it doesn't compile. That's real output from baml check. The agent finds out in under a second, before anything runs, not in production.",
    ],
    html: `${css}
      <style>
        .snip .term{position:absolute;left:1180px;right:140px;top:560px}
        .snip .code .ln.dim{opacity:.25;text-decoration:line-through;text-decoration-color:var(--bad)}
      </style>
      <div class="kicker">Primer</div>
      <h2>Looks like TypeScript. <span data-at="1">Safe like Rust.</span></h2>
      ${Deck.code("p-turns", {
        file: "baml_src/turns.baml", size: 25,
        style: "position:absolute;left:140px;top:290px;width:980px",
        lineAttrs: { 12: 'data-on="1:hl"', 13: 'data-on="1:hl 2:dim"', 14: 'data-on="1:hl"', 15: 'data-on="1:hl"' },
      })}
      <div data-at="2">${Deck.term("one arm deleted", [
        "$ baml check",
        "turns.baml:12:5-14:6 error[E0062]: non-exhaustive match on type ResultTurn | UserTurn; missing: UserTurn { text: _ }",
      ], { size: 24 })}</div>`,
  });

  // ---- P11: five commands, one line of real output each (Sydney demo captures) ----
  const cmds = ["describe", "run", "test", "codequality", "query"];
  Deck.add({
    id: "baml-commands",
    section: "primer",
    kind: "pr cmds",
    notes: [
      "And the toolchain is built for agents. describe: everything about a name in one answer. Its docs, fields, methods, and here the compiler worked out that url can't throw. Instead of grep and reading whole files.",
      "run: call any function from the shell. Its signature is the CLI, so input becomes --input. No test file, no temp project to clean up.",
      "test: only the tests that can reach your change, closest first. The compiler knows the call graph. Here, 5 of 6.",
      "codequality: the compiler measures the code so you don't have to read all of it. This is a TOML parser an agent ported to BAML: 582 functions, and the worst one has a cognitive complexity of 124.",
      "query: SQL over recordings of every run. Here a bug: expand_acronym panicked on \"AIE!\", the exclamation mark. No print statements, no redeploy. (All output is from the Sydney demo captures.)",
    ],
    html: `${css}
      <style>
        .pr.cmds h2{font:500 50px/1.1 var(--mono);letter-spacing:-.02em;color:var(--faint);white-space:nowrap}
        .pr.cmds h2 .sep{color:var(--node)}
        .cmds h2 .c{transition:color .35s var(--ease)}
        .cmds h2 .c.cur{color:var(--accent)}
        .cmds h2 .c.done{color:var(--ink)}
        .cmds .term{position:absolute;left:140px;right:140px;top:270px}
        .cmds .term .l.cmd{margin-top:14px}
        .cmds .term .l.cmd:first-child{margin-top:0}
      </style>
      <div class="kicker">Primer</div>
      <h2>${cmds.map((c, i) => `<span class="c" data-on="${i}-${i}:cur ${i + 1}:done">${c}</span>`).join('<span class="sep"> · </span>')}</h2>
      ${Deck.term("demo projects, AIE Sydney", [
        "$ baml describe Talk",
        "  function url(self) -> string throws never  talk.baml:12-14",
        [1, '$ baml run main -- --input "hello AIE!"'],
        [1, "hello aie!"],
        [2, "$ baml test"],
        [2, "Selected 5 of 6 test declarations affected by changes since `HEAD` (5 reach changed code)"],
        [3, "$ baml codequality"],
        [3, "              total     avg    max  worst"],
        [3, "  cognitive   2,271     3.9    124  parse_in_location  baml_src/ns_go/time.baml:351"],
        [4, "$ baml query \"SELECT input_args['word'] AS word, status FROM spans WHERE span_name = 'user.expand_acronym'\""],
        [4, "word | status"],
        [4, "AIE! | panic_error"],
        [4, "LLM  | return"],
      ], { size: 23 })}`,
  });

  // ---- P12: compile times (benchmark report, section 2) ----
  const bars = [
    { name: "BAML", s: 0.63, label: "0.63 s", baml: true },
    { name: "Go", s: 5.73, label: "5.73 s" },
    { name: "Rust", s: 17.53, label: "17.53 s" },
  ];
  Deck.add({
    id: "compile-bars",
    section: "primer",
    kind: "pr cbars",
    notes: [
      "And we made it fast. A cold compile of a full web app, from nothing: a port of the Harbor Market benchmark app. Rust, release mode: 17 and a half seconds. Go: almost 6.",
      "BAML: 0.63 seconds. Nine times faster than Go, 28 times faster than Rust. It runs fast too: 94 thousand requests a second on a JSON endpoint, against Go's 76 thousand and Rust Axum's 103 thousand. Be honest if asked: on HTML-heavy pages BAML is still slower, because of missing string intrinsics, and that's being fixed. (Preview numbers, Apple M2 Max, 2 Dec 2026.)",
    ],
    html: `${css}
      <style>
        .cbars .rows{position:absolute;left:140px;right:140px;top:370px;display:flex;flex-direction:column;gap:56px}
        .cbars .r{display:grid;grid-template-columns:200px 1fr;align-items:center;height:110px}
        .cbars .nm{font:500 48px/1 var(--sans);color:var(--ink)}
        .cbars .track{position:relative;height:100%;display:flex;align-items:center;gap:28px}
        .cbars .bar{height:100%;border-radius:10px;background:var(--raised);border:2px solid var(--node);transform-origin:0 50%}
        .cbars .bar.b{background:var(--lime);border-color:var(--lime-b)}
        .cbars .v{font:500 52px/1 var(--sans);color:var(--ink);font-variant-numeric:tabular-nums;white-space:nowrap}
        .cbars .r.baml .nm,.cbars .r.baml .v{color:var(--lime-t)}
        .cbars .src{left:140px;top:960px}
      </style>
      <div class="kicker">Primer</div>
      <h2 class="swap"><span data-at="0" data-until="0">Cold build, full web app</span><span data-at="1" data-anim="fade">BAML compiles it in 0.63 s</span></h2>
      <div class="rows">
        ${bars.map((b) => `<div class="r ${b.baml ? "baml" : ""}" ${b.baml ? 'data-at="1"' : ""}>
          <div class="nm">${b.name}</div>
          <div class="track"><div class="bar ${b.baml ? "b" : ""}" style="width:${Math.max(1.6, (b.s / 17.53) * 82).toFixed(1)}%"></div><div class="v">${b.label}</div></div></div>`).join("")}
      </div>
      <span class="src">cold build · Apple M2 Max · Go 1.26 · Rust 1.88 --release · Dec 2026 preview</span>`,
  });

  // ---- P13: our own compiler ----
  Deck.add({
    id: "compiler-port",
    section: "primer",
    kind: "pr port",
    notes: [
      "Is a made-up language any good? We bet our own compiler on it: we ported the BAML compiler from Rust to BAML.",
      "The port took five hours, with Fable 5.2. Remember: porting is close to solved, so pick the language for the agent, not for the human.",
      "And it cut our CI time by 94%: from 17 minutes to under one.",
    ],
    html: `${css}
      <style>
        .port .stats{position:absolute;left:140px;right:140px;top:340px;display:grid;grid-template-columns:1fr 1fr;gap:28px}
        .port .stat{border:1.6px solid var(--rule);border-radius:20px;padding:44px 52px 48px;background:var(--bg)}
        .port .stat .k{font:500 24px/1 var(--sans);letter-spacing:.08em;text-transform:uppercase;color:var(--faint)}
        .port .stat .v{font:500 150px/1 var(--sans);color:var(--ink);margin-top:34px;font-variant-numeric:tabular-nums;letter-spacing:-.03em;white-space:nowrap}
        .port .stat .v small{font-size:.5em;color:var(--muted);letter-spacing:0}
        .port .stat .d{font:400 30px/1.3 var(--sans);color:var(--muted);margin-top:22px;font-variant-numeric:tabular-nums}
        .port .stat.win{background:var(--lime);border-color:var(--lime-b)}
        .port .stat.win .v,.port .stat.win .d{color:var(--lime-t)}
        .port .stat.win .v small{color:var(--lime-t)}
      </style>
      <div class="kicker">Primer</div>
      <h2>We ported our own compiler in five hours</h2>
      <div class="stats">
        <div class="stat" data-at="1"><div class="k">The port</div><div class="v">5 <small>hours</small></div></div>
        <div class="stat win" data-at="2"><div class="k">CI time</div><div class="v">&lt; 1 <small>min</small></div><div class="d">was 17 min · −94%</div></div>
      </div>`,
  });

  // ---- P14: which chapter uses what ----
  // [chapter, x, features]
  const CH = [[3, 230, ["baml run"]], [4, 405, ["A | B"]], [5, 580, ["spawn", "with_timeout"]], [6, 755, ["baml query"]],
    [7, 930, []], [8, 1105, []], [9, 1280, []], [10, 1455, ["defer"]], [11, 1630, ["throw"]]];
  const TY = 520; // the chapter track
  Deck.add({
    id: "today-features",
    section: "primer",
    kind: "pr p-today",
    notes: [
      "Here's where you'll meet each of these today. Chapter 3, <a href=\"#build-chat\">A first agent</a>: baml run. Chapter 4, <a href=\"#build-agent\">Our own loop</a>: a union is the model's menu of actions, like the snippet. Chapter 5, <a href=\"#code-mode\">code mode</a>: spawn and with_timeout run the model's code with a deadline.",
      "Then chapter 6, <a href=\"#observe\">Emitting events</a>: baml query over the traces. Chapters 7 and 8, <a href=\"#save-tools\">saved tools</a> and <a href=\"#search\">search</a>: reflection reads a tool's signature and docs. Chapter 10, <a href=\"#persist\">Remember conversations</a>: defer saves the chat on every way out. Chapter 11, <a href=\"#repair\">Repair a broken tool</a>: a tool throws, we catch it, and the model reads the error. Now let's see what we're building.",
    ],
    html: `${css}
      <style>
        .p-today .track{position:absolute;left:${CH[0][1]}px;width:${CH[8][1] - CH[0][1]}px;top:${TY}px;border-top:3px solid var(--edge)}
        .p-today .dot{position:absolute;top:${TY}px;width:64px;height:64px;margin:-32px 0 0 -32px;border-radius:999px;display:grid;place-items:center;
          font:500 28px/1 var(--mono);color:var(--muted);background:var(--raised);border:2px solid var(--rule)}
        .p-today .dot.on{background:var(--bg);border-color:var(--node);color:var(--ink)}
        .p-today .fs{position:absolute;top:${TY + 66}px;transform:translateX(-50%);display:flex;flex-direction:column;align-items:center;gap:12px}
        .p-today .fs::before{content:"";width:0;height:26px;border-left:2.4px solid var(--edge);margin-top:-32px}
        .p-today .fs .chip{font:500 26px/1 var(--mono);padding:14px 20px;background:var(--bg);border:2.4px solid var(--node);color:var(--ink);box-shadow:var(--shadow);white-space:nowrap}
        .p-today .span78{position:absolute;left:930px;width:175px;top:${TY + 50}px;height:28px;border:2.4px solid var(--edge);border-top:none;border-radius:0 0 10px 10px}
      </style>
      <div class="kicker">Primer</div>
      <h2>The pieces you'll use today</h2>
      <div class="track"></div>
      ${CH.map(([n, x, fs]) => `<div class="dot ${fs.length || n === 7 || n === 8 ? "on" : ""}" style="left:${x}px">${n}</div>`).join("")}
      ${CH.filter(([, , fs]) => fs.length).map(([n, x, fs]) => `<div class="fs" style="left:${x}px" data-at="${n < 6 ? 0 : 1}">${fs.map((f) => `<span class="chip">${f}</span>`).join("")}</div>`).join("")}
      <div data-at="1"><div class="span78"></div><div class="fs" style="left:${(930 + 1105) / 2}px;top:${TY + 104}px"><span class="chip">reflect</span></div></div>`,
  });
})();
