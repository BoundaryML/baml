// Act 3: up the autonomy ladder. Rung 3 (our ARC agents, Prime Agent), rung 4 (Freehand), and a
// model-strength slider. Real values from the ARC kernel agent's recordings (~/aie-sydney-demos/4-arc-agent),
// the tr87 run (~/aie-sydney-demos/5-arc3-agent), primeintellect.ai/blog/prime-agent and
// microsoft.github.io/FreeHand.
(() => {
  const PRIME = "https://www.primeintellect.ai/blog/prime-agent";
  const FREEHAND = "https://microsoft.github.io/FreeHand/";
  const src = (href, label, at = "") => `<a class="src" href="${href}" target="_blank" ${at}>${label}</a>`;
  const prime = (at = "") => src(PRIME, "primeintellect.ai/blog/prime-agent", at);
  const freehand = (at = "") => src(FREEHAND, "microsoft.github.io/FreeHand", at);

  const css = `
    <style>
      .a4 .kicker{position:absolute;left:140px;top:104px}
      .a4 h2.t{position:absolute;left:140px;top:146px;font-size:72px;line-height:1.1;max-width:1640px}
      .a4 h2.t code{font-size:.86em}
      .a4 .shot{left:140px;top:270px;width:1640px;height:690px}
      .a4 .shot.light{background:#fff}
      .a4 .src{left:140px;top:978px}
      .a4 .tick{font:600 40px/1 var(--sans)}
      .a4 .tick.ok{color:var(--ok)}
      .a4 .tick.no{color:var(--bad)}
      .a4 .fn{font:500 23px/1.2 var(--mono);color:var(--ink);border:2.4px solid var(--node);border-radius:14px;background:var(--bg);
        box-shadow:var(--shadow);padding:16px 18px;transition:background .35s var(--ease),border-color .35s var(--ease),opacity .45s var(--ease),transform .45s var(--ease)}
      .a4 .fn.new{background:var(--lime);border-color:var(--lime-b);color:var(--lime-t)}
      .a4 .stats{position:absolute;left:140px;right:140px;top:330px;display:grid;grid-template-columns:1fr 1fr;gap:28px}
      .a4 .stats.low{top:390px}
      .a4 .stat{border:1.6px solid var(--rule);border-radius:20px;padding:40px 52px 44px;background:var(--bg)}
      .a4 .stat .k{font:500 24px/1.2 var(--sans);letter-spacing:.08em;text-transform:uppercase;color:var(--faint)}
      .a4 .stat .v{font:500 170px/1 var(--sans);color:var(--ink);margin-top:30px;font-variant-numeric:tabular-nums;letter-spacing:-.03em}
      .a4 .stat .d{font:400 30px/1.3 var(--sans);color:var(--muted);margin-top:22px}
      .a4 .stat.win{background:var(--lime);border-color:var(--lime-b)}
      .a4 .stat.win .v,.a4 .stat.win .k,.a4 .stat.win .d{color:var(--lime-t)}
      .a4 .stat.lose .v{color:var(--bad)}
      .a4 svg.edges text{font:400 22px var(--sans);fill:var(--muted)}
      .a4 svg.edges marker path{fill:var(--edge);stroke:none}
    </style>`;
  const arrow = `<defs><marker id="a4-arr" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M0 0 L10 5 L0 10 z"/></marker></defs>`;

  Deck.title("act-3", "talk", "Act 3", "Up the autonomy ladder", [
    "Code mode works, and search and describe fix the prompt size. Now let's keep climbing the ladder: Rung 3 and Rung 4.",
  ]);

  // ================================================================ problem with rung 2
  Deck.add({
    id: "rung-2-gap",
    section: "talk",
    kind: "statement",
    notes: [
      "There's still one problem with Rung 2. The model writes a script, runs it, gets the answer, and then throws the code away. Next task, it starts from scratch — no saved helpers, no lessons learned.",
    ],
    html: `<div class="kicker">The limit of Rung 2</div><h2>Rung 2 solves the task, then throws the code away</h2>`,
  });

  // ================================================================ rung 3
  Deck.add({
    id: "rung-3",
    section: "talk",
    kind: "a4",
    notes: [
      "Rungs 1 and 2 were Act 2: the model picks one tool per turn, then the model writes the whole program. Rung 3: the agent keeps its code, between turns and between tasks, and edits it. Two examples: our own ARC agent, then Prime Agent.",
    ],
    html: `${css}
      <div class="kicker">&nbsp;</div>
      <h2 class="t">Rung 3: the agent keeps its code</h2>
      ${Deck.ladder({ cur: 3, done: [1, 2], style: "left:140px;top:300px;width:1100px" })}`,
  });

  // ================================================================ the kernel loop
  // Puzzle 6cdd2623 in run arc-20261202T052641: cell 1 gets example 3 wrong, cell 2 solves it.
  Deck.add({
    id: "kernel-loop",
    section: "talk",
    kind: "a4 kl",
    notes: [
      "Our ARC agent, written in BAML: <code>~/aie-sydney-demos/4-arc-agent</code>. Its only tool is a persistent kernel. Each turn the model (Sonnet, through the Claude Code CLI) writes one cell of BAML definitions, including a <code>solve(grid)</code> function. At most five cells a puzzle.",
      "A real cell from puzzle 6cdd2623. Its thought: \"Matching colours on opposite border cells define full-width/height lines; everything else is cleared.\" The kernel merges the cell into its library and compiles the whole library at runtime.",
      "The kernel runs <code>solve</code> on every training example and sends back what went wrong. Here: examples 1 and 2 right, example 3 wrong, with the grid it produced.",
      "Cell 2: \"Only the rarest colour (4 border markers) forms lines; other colours are noise that can coincidentally align.\" All three examples pass, so the grader runs the hidden test. Correct.",
    ],
    html: `${css}
      <style>
        .kl .node b{font-size:34px}
        .kl .m{left:140px;top:520px;width:300px;text-align:center}
        .kl .k{left:1390px;top:520px;width:390px;text-align:center}
        .kl .cellc{left:600px;top:400px;width:680px}
        .kl .cellc b{font:500 22px/1 var(--mono);color:var(--muted);margin-bottom:12px}
        .kl .cellc .q{display:block;font:400 30px/1.4 var(--sans);color:var(--ink)}
        .kl .cellc code{display:block;margin-top:14px;font:400 20px/1.4 var(--mono);color:var(--muted)}
        .kl .cellc.c2{background:var(--lime);border-color:var(--lime-b)}
        .kl .cellc.c2 b,.kl .cellc.c2 .q{color:var(--lime-t)}
        .kl .res{position:absolute;left:600px;top:830px;width:680px;text-align:center;font:400 26px/1.3 var(--mono);color:var(--muted);background:var(--bg);padding:6px 0}
        .kl .res .tick{font-size:32px;margin:0 6px}
        .kl .packet.go1{animation:kl-a 1.2s var(--ease) forwards}
        .kl .packet.go2{animation:kl-b 1.6s var(--ease) forwards}
        @keyframes kl-a{0%{opacity:0;left:450px;top:582px}10%{opacity:1}90%{opacity:1}100%{opacity:0;left:1380px;top:582px}}
        @keyframes kl-b{0%{opacity:0;left:1585px;top:664px}10%{opacity:1}35%{left:1585px;top:800px}85%{left:290px;top:800px;opacity:1}100%{opacity:0;left:290px;top:664px}}
      </style>
      <div class="kicker">Our ARC agent · puzzle 6cdd2623</div>
      <h2 class="t">Our ARC agent writes one cell at a time</h2>
      <svg class="edges" viewBox="0 0 1920 1080">${arrow}
        <line x1="444" y1="582" x2="592" y2="582" marker-end="url(#a4-arr)" data-at="1"/>
        <line x1="1284" y1="582" x2="1382" y2="582" marker-end="url(#a4-arr)" data-at="1"/>
        <path d="M1585 664 L1585 800 L290 800 L290 672" marker-end="url(#a4-arr)" data-at="2"/>
      </svg>
      <div class="node m"><b>model</b><small>writes a cell</small></div>
      <div class="node k"><b>kernel</b><small>compile · run every example</small></div>
      <div class="node cellc" data-at="1" data-until="2"><b>cell 1</b>
        <span class="q">“Matching colours on opposite border cells define full-width/height lines”</span>
        <code>function solve(grid: int[][]) -&gt; int[][] { … }</code></div>
      <div class="node cellc c2" data-at="3"><b>cell 2</b>
        <span class="q">“Only the rarest colour (4 border markers) forms lines”</span>
        <code>function solve(grid: int[][]) -&gt; int[][] { … }</code></div>
      <div class="packet" data-on="1-1:go1 3-3:go1"></div>
      <div class="packet" data-on="2-2:go2"></div>
      <div class="res" data-at="2" data-until="2">examples <span class="tick ok">✓</span><span class="tick ok">✓</span><span class="tick no">✗</span></div>
      <div class="res" data-at="3">examples <span class="tick ok">✓</span><span class="tick ok">✓</span><span class="tick ok">✓</span> · hidden test <span class="tick ok">✓</span></div>`,
  });

  // ================================================================ the check, on the real grids
  // 6cdd2623's training pairs (tasks/6cdd2623.json) and what cell 1's solve returned on example 3 (recording).
  const ARC = ["#000000", "#0074d9", "#ff4136", "#2ecc40", "#ffdc00", "#aaaaaa", "#f012be", "#ff851b", "#7fdbff", "#870c25"];
  const T6 = [
    ["0000022000030000020000|2000002000000200000000|0000005205205000002000|0000550000000020000020|5002020000000020000000|0002000200200000002050|0020000005500500000250|0000000000000200002000|3005502500000000000023|0000000002025050002000|0020000050030000050500",
     "0000000000030000000000|0000000000030000000000|0000000000030000000000|0000000000030000000000|0000000000030000000000|0000000000030000000000|0000000000030000000000|0000000000030000000000|3333333333333333333333|0000000000030000000000|0000000000030000000000"],
    ["00000800000000000000|00000000008010000000|00000000100010000000|20000000000000000002|00000000000000000810|00000000000000000000|00000100100108000000|00000000000000000000|08008000000008100000|00000000000000800001|00000000000000000000|20000000800100000002|80000000000000000800",
     "00000000000000000000|00000000000000000000|00000000000000000000|22222222222222222222|00000000000000000000|00000000000000000000|00000000000000000000|00000000000000000000|00000000000000000000|00000000000000000000|00000000000000000000|22222222222222222222|00000000000000000000"],
    ["04400004000008040|00404000000000000|00000000000000405|40040000000000000|00004000500000000|00000004500000005|04000500004000400|00000000000000054|00000000000040000|00000040000400000|80000000000000008|40000000000000400|05000000000040040|00000040400000040|40404000450008000",
     "00000000000008000|00000000000008000|00000000000008000|00000000000008000|00000000000008000|00000000000008000|00000000000008000|00000000000008000|00000000000008000|00000000000008000|88888888888888888|00000000000008000|00000000000008000|00000000000008000|00000000000008000"],
  ];
  const GOT3 = "00400000000008000|00400000000008000|00400000000008000|00400000000008000|00400000000008000|00400000000008000|00400000000008000|00400000000008000|00400000000008000|00400000000008000|88888888888888888|00400000000008000|00400000000008000|00400000000008000|00400000000008000";
  const grid = (s, px, extra = "") => {
    const rows = s.split("|"), h = rows.length, w = rows[0].length;
    let r = "";
    rows.forEach((row, y) => [...row].forEach((c, x) => {
      r += `<rect x="${x * px + 1}" y="${y * px + 1}" width="${px - 1}" height="${px - 1}" fill="${ARC[+c]}"/>`;
    }));
    return `<svg class="g" width="${w * px + 1}" height="${h * px + 1}" viewBox="0 0 ${w * px + 1} ${h * px + 1}" style="background:#4a4a4a">${r}${extra}</svg>`;
  };
  const PX = 12;
  const COLX = [420, 880, 1340];

  Deck.add({
    id: "kernel-check",
    section: "talk",
    kind: "a4 kc",
    notes: [
      "The puzzle's three training examples: input on top, expected output below. The rule: the colour that marks both ends of a row or column draws a line across it. Everything else is noise and gets cleared.",
      "Cell 1 drew a line for any colour that matched on opposite borders. On example 3 a yellow noise cell happens to line up, so it drew an extra yellow column. The kernel says: example 3 wrong, here is your grid. That is the whole feedback signal: compile, run every example, check.",
      "Cell 2 keeps only the rarest colour. All three examples pass.",
      "Only then does the grader run the hidden test, which the model never sees. Correct: solved in two cells.",
    ],
    html: `${css}
      <style>
        .kc .row-l{position:absolute;left:140px;width:260px;font:500 20px/1 var(--sans);letter-spacing:.08em;text-transform:uppercase;color:var(--faint)}
        .kc .gw{position:absolute;width:420px;height:200px;display:flex;align-items:center;justify-content:center}
        .kc .g{display:block;border-radius:4px}
        .kc .cap{position:absolute;width:420px;text-align:center;font:400 20px/1 var(--mono);color:var(--bad)}
        .kc .tk{position:absolute;width:420px;text-align:center}
        .kc .tk .tick{font-size:52px}
        .kc .solved{position:absolute;left:420px;top:930px;display:flex;align-items:center;gap:16px;font:500 26px/1 var(--sans);color:var(--muted)}
        .kc .solved .chip{font-size:24px;background:var(--lime);border-color:var(--lime-b);color:var(--lime-t)}
      </style>
      <div class="kicker">Our ARC agent · puzzle 6cdd2623</div>
      <h2 class="t">It tests every example before answering</h2>
      <div class="row-l" style="top:376px">input</div>
      <div class="row-l" style="top:590px">expected</div>
      <div class="row-l" style="top:768px" data-at="1">cell 1</div>
      <div class="row-l" style="top:848px" data-at="2">cell 2</div>
      ${T6.map(([i, o], n) => `
        <div class="gw" style="left:${COLX[n]}px;top:286px">${grid(i, PX)}</div>
        <div class="gw" style="left:${COLX[n]}px;top:500px">${grid(o, PX)}</div>`).join("")}
      <div class="gw" style="left:${COLX[2]}px;top:500px" data-at="1" data-until="1" data-anim="fade">${grid(GOT3, PX,
        `<rect x="${2 * PX - 1}" y="0" width="${PX + 3}" height="${15 * PX + 1}" fill="none" stroke="#C0321F" stroke-width="3" rx="3"/>`)}</div>
      <div class="cap" style="left:${COLX[2]}px;top:708px" data-at="1" data-until="1">cell 1 returned this</div>
      ${[0, 1, 2].map((n) => `<div class="tk" style="left:${COLX[n]}px;top:752px" data-at="1"><span class="tick ${n < 2 ? "ok" : "no"}">${n < 2 ? "✓" : "✗"}</span></div>`).join("")}
      ${[0, 1, 2].map((n) => `<div class="tk" style="left:${COLX[n]}px;top:832px" data-at="2"><span class="tick ok">✓</span></div>`).join("")}
      <div class="solved" data-at="3">hidden test <span class="tick ok" style="font-size:40px">✓</span><span class="chip">solved in 2 cells</span></div>`,
  });

  // ================================================================ the library
  // Run arc-20261202T060302 (five evaluation puzzles, fresh kernel): .agent/cells.json and .agent/library/.
  const LIB = [
    ["981571dc", ["fill_by_symmetry"]],
    ["0607ce86", ["dense_flags", "run_offsets", "majority_colour", "denoise_tile_lattice"]],
    ["09c534e7", ["spread_seed_labels", "is_solid_interior"]],
    ["9def23fe", ["colour_bbox", "ray_if_clear"]],
    ["e41c6fd3", ["align_tops_to_colour"]],
  ];
  Deck.add({
    id: "kernel-library",
    section: "talk",
    kind: "a4 lib",
    notes: [
      "Every helper with a <code>///</code> doc line becomes part of a library, listed in the prompt for every later puzzle and saved as real .baml files in <code>.agent/library/</code>. This is one run over five puzzles from the public ARC evaluation set, the hardest ones we tried. It solved all five. First puzzle: <code>fill_by_symmetry</code>.",
      "Second puzzle, a noisy lattice of tiles: four helpers, <code>dense_flags</code>, <code>run_offsets</code>, <code>majority_colour</code>, <code>denoise_tile_lattice</code>.",
      "Third: <code>spread_seed_labels</code> and <code>is_solid_interior</code>.",
      "Fourth: <code>colour_bbox</code>, the bounding box of a colour, and <code>ray_if_clear</code>.",
      "Fifth: <code>align_tops_to_colour</code>.",
      "And it calls <code>colour_bbox</code>, written one puzzle earlier. Nobody told it to; the library was in its prompt. That's the point of keeping code: the next task starts with more tools than the last.",
    ],
    html: `${css}
      <style>
        .lib .pc{position:absolute;top:300px;width:316px}
        .lib .pc .id{font:500 22px/1 var(--mono);color:var(--muted);margin-bottom:18px;display:flex;align-items:center;gap:10px}
        .lib .pc .id .chip{font-size:18px;padding:6px 12px;background:var(--lime);border-color:var(--lime-b);color:var(--lime-t)}
        .lib .pc .fn{margin-bottom:12px}
        .lib .calls{margin-top:6px;font:400 20px/1.3 var(--sans);color:var(--lime-t)}
        .lib .calls code{font:500 20px/1 var(--mono)}
      </style>
      <div class="kicker">Our ARC agent · 5 evaluation puzzles</div>
      <h2 class="t">Good helpers become a library</h2>
      ${LIB.map(([id, fns], i) => `
        <div class="pc" style="left:${140 + i * 332}px" data-at="${i}">
          <div class="id">${id}<span class="chip">solved</span></div>
          ${fns.map((f) => `<div class="fn" data-on="${i}-${i}:new${f === "colour_bbox" ? " 5:new" : ""}">${f}</div>`).join("")}
          ${i === 4 ? `<div class="calls" data-at="5">calls <code>colour_bbox()</code></div>` : ""}
        </div>`).join("")}`,
  });

  // ================================================================ one lesson
  // e41c6fd3 in run arc-20261202T060302: cell 1 failed to compile; Distill (haiku) wrote this lesson.
  Deck.add({
    id: "kernel-lesson",
    section: "talk",
    kind: "a4 les",
    notes: [
      "After each puzzle a second, cheaper model call (Haiku) reads what happened and writes at most one lesson. Prime Agent calls this <code>/refine</code>. On puzzle e41c6fd3, cell 1 didn't compile: it started a string with an empty backtick string, which BAML rejects.",
      "So the lesson it kept is about BAML, not ARC. Lessons are saved in <code>.agent/lessons.json</code> and go into the prompt for every later puzzle. Other lessons from the same run were about symmetry and flood fill.",
    ],
    html: `${css}
      <style>
        .les .err{position:absolute;left:140px;top:320px;width:1640px;border:2.4px solid #E9B3AA;background:#FBEDEA;border-radius:16px;padding:22px 30px;
          font:400 25px/1.5 var(--mono);color:var(--bad)}
        .les .err b{display:block;font:500 20px/1 var(--sans);letter-spacing:.08em;text-transform:uppercase;color:var(--faint);margin-bottom:12px}
        .les .lesson{position:absolute;left:140px;top:540px;width:1640px;border:2.4px solid var(--yellow-b);background:var(--yellow);border-radius:16px;padding:28px 34px;
          font:400 36px/1.45 var(--serif);color:var(--yellow-t)}
        .les .lesson b{display:block;font:500 20px/1 var(--sans);letter-spacing:.08em;text-transform:uppercase;color:var(--yellow-t);opacity:.75;margin-bottom:16px}
        .les .lesson code{font:400 .82em var(--mono);background:rgba(255,255,255,.55);padding:1px 8px;border-radius:6px}
      </style>
      <div class="kicker">Our ARC agent · puzzle e41c6fd3</div>
      <h2 class="t">It keeps one lesson per puzzle</h2>
      <div class="err"><b>cell 1 · didn't compile</b>in inspect, line 2: invalid syntax: Unclosed backtick string (expected \`\`)</div>
      <div class="lesson" data-at="1"><b>lesson kept</b>“In BAML, start an accumulator with <code>let s = "";</code>, not an empty backtick string
        (<code>\`\`</code>), which fails to parse with "Unclosed backtick string"; backtick strings are only for non-empty
        <code>\${...}</code> interpolation.”</div>`,
  });

  // ================================================================ the scores
  Deck.add({
    id: "kernel-scores",
    section: "talk",
    kind: "a4 a4sc",
    notes: [
      "Writes code: 73 of 74 puzzle attempts solved, hidden test included. Answers directly: a tool-less baseline with the same model and the same loop, which writes the rule in words while a second call applies it, solved 15 of 21 attempts. <b>Check before quoting:</b> both numbers pool every recorded run, 13 runs for the agent: repeated runs of the same 12 easy puzzles, two rehearsal runs that replay scripted cells, a Haiku run and probes. And 15/21 counts attempts, not puzzles: one puzzle failed five times.",
      "The fair comparison is the same puzzles in the same run: on the 12 harder and 5 evaluation puzzles, the agent solved 16 of 17 and the tool-less baseline 15 of 17. Writing code helps, but on this small set the gap is small. Say that out loud.",
    ],
    html: `${css}
      <style>
        .a4sc .row{position:absolute;left:140px;width:1640px;display:grid;grid-template-columns:440px 1fr 260px;align-items:center;gap:36px}
        .a4sc .row .l{font:500 46px/1.1 var(--sans);color:var(--ink)}
        .a4sc .row .bar{height:64px;border-radius:12px;background:var(--raised);border:1.6px solid var(--rule);position:relative;overflow:hidden}
        .a4sc .row .bar i{position:absolute;left:0;top:0;bottom:0;border-radius:10px}
        .a4sc .row .v{font:500 84px/1 var(--sans);color:var(--ink);font-variant-numeric:tabular-nums;letter-spacing:-.02em;text-align:right}
        .a4sc .row.cd .bar i{background:var(--lime);border-right:2.4px solid var(--lime-b)}
        .a4sc .row.cd .v{color:var(--lime-t)}
        .a4sc .row.dir .bar i{background:var(--node)}
        .a4sc .fair{position:absolute;left:140px;top:770px;font:400 36px/1.3 var(--sans);color:var(--muted)}
        .a4sc .fair b{color:var(--ink);font-weight:500;font-variant-numeric:tabular-nums}
        .a4sc .foot{position:absolute;left:140px;top:900px;font:400 22px/1.3 var(--mono);color:var(--faint)}
      </style>
      <div class="kicker">Our ARC agent · all recorded runs</div>
      <h2 class="t">73 of 74 with code. 15 of 21 without.</h2>
      <div class="row cd" style="top:330px"><span class="l">Writes code</span><span class="bar"><i style="width:${73 / 74 * 100}%"></i></span><span class="v">73/74</span></div>
      <div class="row dir" style="top:520px"><span class="l">Answers directly</span><span class="bar"><i style="width:${15 / 21 * 100}%"></i></span><span class="v">15/21</span></div>
      <div class="fair" data-at="1">Same 17 harder puzzles: <b>16</b> vs <b>15</b></div>
      <div class="foot">pooled runs, scripted rehearsals included</div>`,
  });

  // ================================================================ ARC-AGI-3: tr87
  // assets/a4-tr87-frames.png: the 127 frames of run arc3-tr87-alone-1, 64x64 each, stacked. Frame k is after action k+1.
  const LEVEL_AT = [21, 64, 103, 126]; // the action that completed each level
  const sprite = (k, size, extra = "") =>
    `<div class="fr" style="width:${size}px;height:${size}px;background-size:${size}px auto;background-position:0 ${-k * size}px;${extra}"></div>`;
  const frameCss = `<style>.a4 .fr{background-image:url(assets/a4-tr87-frames.png);background-repeat:no-repeat;image-rendering:pixelated;border-radius:10px;
    border:1.6px solid var(--rule);box-shadow:var(--shadow)}</style>`;
  const STARTS = [[0, "level 1"], [20, "level 2"], [63, "level 3"], [102, "level 4"], [125, "level 5"]];

  Deck.add({
    id: "arc3-tr87",
    section: "talk",
    kind: "a4 a4tr",
    notes: [
      "Now the same idea on ARC-AGI-3. This is game tr87, played offline. The official Python engine (the <code>arc-agi</code> toolkit) runs the game; BAML gets two callbacks, <code>reset</code> and <code>step</code>, and owns everything else: the loop, the model calls and the recordings. Nobody tells the model the rules or the goal.",
      "These are real frames from our run, one at the start of each level. Each level is a translation puzzle: rules at the top, an input row of glyphs, an answer row you edit with a cursor. The model had to work all of that out by pressing keys and watching what changed.",
    ],
    html: `${css}${frameCss}
      <style>
        .a4tr .strip{position:absolute;left:140px;top:330px;display:flex;gap:35px}
        .a4tr .strip .l{margin-top:18px;font:500 22px/1 var(--sans);letter-spacing:.08em;text-transform:uppercase;color:var(--faint)}
      </style>
      <div class="kicker">ARC-AGI-3 · game tr87</div>
      <h2 class="t">Same loop, now on ARC-AGI-3</h2>
      <div class="strip">${STARTS.map(([k, l], i) => `<div ${i ? `data-at="1"` : ""}>${sprite(k, 300)}<div class="l">${l}</div></div>`).join("")}</div>`,
  });

  Deck.add({
    id: "arc3-inspect",
    section: "talk",
    kind: "a4 ins",
    notes: [
      "The kernel version of the player can add a cell each turn, like the ARC agent. It has two hooks: <code>inspect(screen)</code> runs on every new screen and its output goes into the prompt; <code>act(screen)</code> can compute a whole run of moves. This is the real <code>inspect()</code> it wrote on its first turn in run arc3-kernel-tr87-20261202T065628 (abridged: three helpers left out).",
      "On the next turn it saw this: every glyph box on the screen read out exactly, plus the cursor and the move budget. The model no longer squints at 4,096 characters; its own code reads the screen for it.",
      "And its next thought used it: \"Input glyphs match example a-glyphs up to rotation.\" Honest caveat: that recorded kernel run is only two turns long and never wrote an <code>act()</code>. The long run on the next slide is the plain player.",
    ],
    html: `${css}
      <style>
        .ins .code{position:absolute;left:140px;top:290px;width:1000px}
        .ins .view{position:absolute;left:1180px;top:290px;width:600px;background:var(--panel);border:1.6px solid var(--rule);border-radius:16px;padding:20px 24px}
        .ins .view b{display:block;font:500 18px/1 var(--sans);letter-spacing:.08em;text-transform:uppercase;color:var(--faint);margin-bottom:14px}
        .ins .view pre{margin:0;font:400 17.5px/1.6 var(--mono);color:var(--body);white-space:pre}
        .ins .think{position:absolute;left:1180px;top:640px;width:600px}
        .ins .think .bubble{font-size:28px}
      </style>
      <div class="kicker">ARC-AGI-3 · the kernel player, turn 1</div>
      <h2 class="t">It writes <code>inspect()</code> to read the screen</h2>
      ${Deck.code("a4-tr87-inspect", { file: "cell, turn 1", size: 21, style: "position:absolute;left:140px;top:290px;width:1000px" })}
      <div class="view" data-at="1"><b>inspect() returned</b><pre>(4,12) col 10: #####/#...#/##.##/#...#/#...#
(4,22) col 7: ####./#..##/#...#/##..#/.####
(4,35) col 10: #...#/#####/..#../#####/#...#
(4,45) col 7: ####./#..#./#..##/#..#./####.
(13,12) col 10: ....#/..#.#/#####/..#.#/....#
…
cursor r48:[15, 16, 17, 18, 19] r49:[15, 19] …
bar 64</pre></div>
      <div class="think" data-at="2"><span class="bubble reply">“Input glyphs match example a-glyphs up to rotation”</span></div>`,
  });

  Deck.add({
    id: "arc3-replay",
    section: "talk",
    kind: "a4 rp",
    notes: [
      "Here's a full recorded run, arc3-tr87-alone-1. This is the plain player: same loop, same model (Sonnet), no kernel, just its own notes between turns. 33 model calls, about 27 minutes.",
      "The replay, every frame from the recording. Watch the counters: level 1 done at action 21, level 2 at 64, level 3 at 103, level 4 at 126. 127 actions in all, then the run stopped partway into level 5 of 6.",
      "Per level, against the baseline action counts that ship with the game (games.json): 21 vs 54, 43 vs 58, 39 vs 40, 23 vs 45. I'm not sure those baselines are human medians, so say 'the game's baseline'.",
    ],
    html: `${css}${frameCss}
      <style>
        .rp .screen{position:absolute;left:140px;top:290px}
        .rp .ctr{position:absolute;left:840px;top:300px;display:flex;gap:60px}
        .rp .ctr .k{font:500 22px/1 var(--sans);letter-spacing:.08em;text-transform:uppercase;color:var(--faint)}
        .rp .ctr .v{font:500 120px/1 var(--sans);color:var(--ink);margin-top:16px;font-variant-numeric:tabular-nums;letter-spacing:-.02em}
        .rp .ctr .v small{font-size:44px;color:var(--faint);margin-left:8px}
        .rp table{position:absolute;left:840px;top:540px;width:820px;border-collapse:collapse;font:400 30px/1 var(--sans);font-variant-numeric:tabular-nums}
        .rp th{font:500 20px/1 var(--sans);letter-spacing:.08em;text-transform:uppercase;color:var(--faint);text-align:left;padding:0 0 16px}
        .rp td{padding:16px 0;border-top:1.6px solid var(--rule);color:var(--body)}
        .rp td.n{color:var(--ink);font-weight:500}
        .rp th.r,.rp td.r{text-align:right}
        .rp .lv{transition:color .3s}
        .rp .lv.hit{color:var(--lime-t)}
      </style>
      <div class="kicker">ARC-AGI-3 · tr87 · the plain player, no kernel</div>
      <h2 class="t">4 levels in 127 actions</h2>
      <div class="screen">${sprite(0, 600)}</div>
      <div class="ctr">
        <div><div class="k">actions</div><div class="v"><span class="an">1</span><small>/ 127</small></div></div>
        <div><div class="k">levels done</div><div class="v lv"><span class="ln">0</span></div></div>
      </div>
      <table data-at="2">
        <tr><th>level</th><th class="r">our agent</th><th class="r">game's baseline</th></tr>
        ${[[1, 21, 54], [2, 43, 58], [3, 39, 40], [4, 23, 45]].map(([l, a, b]) =>
          `<tr><td>${l}</td><td class="r n">${a}</td><td class="r">${b}</td></tr>`).join("")}
      </table>`,
    onStep(el, k) {
      const fr = el.querySelector(".screen .fr");
      const show = (i) => {
        fr.style.backgroundPosition = `0 ${-i * 600}px`;
        const n = i + 1, lv = LEVEL_AT.filter((a) => a <= n).length;
        el.querySelector(".an").textContent = n;
        el.querySelector(".ln").textContent = lv;
        el.querySelector(".lv").classList.toggle("hit", lv > 0);
      };
      clearInterval(el._a4t);
      if (k === 0) return show(0);
      if (k >= 2) return show(126);
      let i = 0;
      show(0);
      el._a4t = setInterval(() => {
        if (!el.classList.contains("active") || i >= 126) return clearInterval(el._a4t);
        show(++i);
      }, 85);
    },
  });

  // the ARC-AGI-3 loop, with quotes from our tr87 runs (plain player's notes, kernel player's turns)
  const LOOP = [
    ["act", "“pressing 1 once to learn what it does”"],
    ["observe", "“ACTION1 cycles the selected 7-glyph (confirmed)”"],
    ["hypothesize", "“goal = 7-row is the translation of the a-row”"],
    ["code", "“inspect now names each glyph”"],
    ["keep", "“Levels 1,2,3 solved this way”"],
    ["next level", "“LEVEL 5 (new): cursor is in the RULES area”"],
  ];
  const CX = 960, CY = 640, RX = 560, RY = 255;
  const pt = (deg) => [CX + RX * Math.cos((deg * Math.PI) / 180), CY + RY * Math.sin((deg * Math.PI) / 180)];
  const ANG = [-90, -30, 30, 90, 150, 210];
  Deck.add({
    id: "arc3-loop",
    section: "talk",
    kind: "a4 lp",
    notes: [
      "How do you play a game with no instructions? The loop, with real quotes from our tr87 runs. Act: \"pressing 1 once to learn what it does.\"",
      "Observe what changed: \"ACTION1 cycles the selected 7-glyph (confirmed).\"",
      "Hypothesize the goal: \"goal = 7-row is the translation of the a-row via the rules.\"",
      "Code it, so the next look is exact: the kernel player's notes say \"Kernel inspect now names each glyph.\"",
      "Keep what works: by turn 32 its notes say \"Levels 1,2,3 solved this way.\"",
      "Next level, new mechanic: \"LEVEL 5 (new): cursor is in the RULES area, so we probably must edit rules.\" And round again. A harness that keeps code and notes between levels is what turns this into progress. Prime Agent takes this pattern much further.",
    ],
    html: `${css}
      <style>
        .lp .node{width:400px;text-align:center;transform:translate(-50%,-50%)}
        .lp .node.shown{transform:translate(-50%,-50%)}
        .lp .node[data-at]:not(.shown){transform:translate(-50%,calc(-50% + 10px))}
        .lp .node b{font-size:30px}
        .lp .node small{font:400 20px/1.35 var(--sans);color:var(--muted)}
      </style>
      <div class="kicker">ARC-AGI-3 · quotes from our tr87 runs</div>
      <h2 class="t">It plays, guesses the rules, keeps what works</h2>
      <svg class="edges" viewBox="0 0 1920 1080">${arrow}
        ${ANG.map((a, i) => {
          const [x1, y1] = pt(a + 17), [x2, y2] = pt(ANG[(i + 1) % 6] - 19 + (i === 5 ? 360 : 0));
          return `<path d="M${x1.toFixed(0)} ${y1.toFixed(0)} A ${RX} ${RY} 0 0 1 ${x2.toFixed(0)} ${y2.toFixed(0)}" marker-end="url(#a4-arr)" data-at="${i + 1}"/>`;
        }).join("")}
      </svg>
      ${LOOP.map(([t, q], i) => {
        const [x, y] = pt(ANG[i]);
        return `<div class="node" style="left:${x.toFixed(0)}px;top:${y.toFixed(0)}px" data-at="${i}" data-on="${i}-${i}:hot"><b>${t}</b><small>${q}</small></div>`;
      }).join("")}`,
  });

  // ================================================================ Prime Agent
  Deck.add({
    id: "prime-harness",
    section: "talk",
    kind: "a4",
    notes: [
      "Prime Agent, from Prime Intellect, published 5 August 2026. The same shape as our ARC agent, taken much further: the agent can rewrite its own harness.",
      "The middle: one tool, a persistent IPython kernel. The model writes code; skills, tools and <code>rlm</code> are functions in that kernel. Sub-agents are other prime-agent instances.",
      "The bottom: the Continual Harness. It reads the trajectory across turns and writes back to the harness state: the prompt, memory, skills and sub-agents.",
    ],
    html: `${css}
      <div class="kicker">Prime Intellect · 5 August 2026</div>
      <h2 class="t">Prime Agent rewrites its own harness</h2>
      <div class="shot" style="width:1080px" data-zoom='{"0":[0.275,0.255,0.45,0.46]}'>
        <div class="cv">
          <img src="screenshots/prime-agent-architecture.webp" alt="Prime Agent's architecture: model, IPython kernel, sub-agents, Continual Harness">
          <div class="mark" data-at="1" data-until="1" style="left:46.2%;top:31.8%;width:13.2%;height:17.5%"></div>
          <div class="mark" data-at="2" style="left:29%;top:56.1%;width:41.9%;height:12.5%"></div>
        </div>
      </div>
      ${prime()}`,
  });

  Deck.add({
    id: "prime-kernel",
    section: "talk",
    kind: "a4 a4pk",
    notes: [
      "Prime Agent is an RLM, a recursive language model. The post: it \"treats context as a variable and subagent delegation as function calls inside a REPL.\" One tool: the kernel.",
      "Context is a variable. A two-million-token log doesn't go in the prompt; it sits in the kernel and the model writes code to slice it, search it, summarise it. Same idea as code mode in Act 2.",
      "Tools and skills are just functions it can call from that code.",
      "And <code>rlm</code> itself is a function: that's how it spawns sub-agents. Next slide.",
    ],
    html: `${css}
      <style>
        .a4pk .m{left:140px;top:460px;width:300px;text-align:center}
        .a4pk .proc{left:620px;top:300px;width:1160px;height:480px}
        .a4pk .v{width:500px}
        .a4pk .v b{font-family:var(--mono)}
      </style>
      <div class="kicker">Prime Agent</div>
      <h2 class="t">One tool: a Python kernel</h2>
      <svg class="edges" viewBox="0 0 1920 1080">${arrow}
        <path d="M444 500 L612 500" marker-end="url(#a4-arr)"/>
        <path d="M612 580 L452 580" marker-end="url(#a4-arr)"/>
        <text x="470" y="486">runs code</text><text x="470" y="616">results</text>
      </svg>
      <div class="node m"><b>model</b><small>writes code</small></div>
      <div class="proc"><span class="lbl">IPython kernel · persistent</span></div>
      <div class="node v" style="left:700px;top:390px" data-at="1" data-on="1-1:hot"><b>context</b><small>a variable, not a prompt</small></div>
      <div class="node v" style="left:1220px;top:390px" data-at="2"><b>tools</b><small>functions</small></div>
      <div class="node v" style="left:700px;top:600px" data-at="2"><b>skills</b><small>functions</small></div>
      <div class="node v" style="left:1220px;top:600px" data-at="3" data-on="3:new"><b>rlm()</b><small>sub-agents</small></div>
      ${prime()}`,
  });

  Deck.add({
    id: "prime-subagents",
    section: "talk",
    kind: "a4 ps",
    notes: [
      "A sub-agent is a function call. This is the post's own example: spawn an auth expert, named so you can message it later. <code>await rlm(...)</code> returns a handle when the child is admitted, not its answer; the answer comes back as a message. Each sub-agent is another prime-agent instance with its own kernel.",
      "Parallel: fan out with <code>asyncio.gather</code>.",
      "Background: <code>create_task</code>, keep working, check later.",
      "Persistent: named, so you can message it again later. All of it is ordinary code the model writes.",
    ],
    html: `${css}
      <style>
        .ps .node{width:520px;top:640px}
        .ps .node small{font-size:22px}
      </style>
      <div class="kicker">Prime Agent</div>
      <h2 class="t">Sub-agents are function calls</h2>
      ${Deck.code("a4-rlm", { file: "in the kernel", size: 30, style: "position:absolute;left:140px;top:290px;width:1640px" })}
      <div class="node" style="left:140px" data-at="1"><b>parallel</b><small>asyncio.gather(...)</small></div>
      <div class="node" style="left:700px" data-at="2"><b>background</b><small>create_task(...)</small></div>
      <div class="node" style="left:1260px" data-at="3"><b>persistent</b><small>named, message later</small></div>
      ${prime()}`,
  });

  // the Continual Harness: four parts, each with the same CRUD surface
  const H4 = [
    ["prompt", "create_prompt_note(…)"],
    ["sub-agents", "create_subagent(…)"],
    ["skills", "create_skill(…)"],
    ["memory", "create_memory(…)"],
  ];
  const hcss = `
    <style>
      .ch .hb{position:absolute;width:395px;border:2.4px solid var(--node);border-radius:16px;background:var(--bg);box-shadow:var(--shadow);padding:22px 24px;
        transition:background .35s var(--ease),border-color .35s var(--ease),opacity .45s var(--ease),transform .45s var(--ease)}
      .ch .hb b{display:block;font:500 34px/1.2 var(--sans);color:var(--ink)}
      .ch .hb small{display:block;margin-top:8px;font:400 19px/1.3 var(--mono);color:var(--muted)}
      .ch .crud{display:flex;gap:10px;margin-top:18px}
      .ch .crud span{width:44px;height:44px;border-radius:999px;display:grid;place-items:center;font:500 20px/1 var(--mono);
        background:var(--raised);border:1.6px solid var(--rule);color:var(--faint);transition:all .35s var(--ease)}
      .ch .crud.on span{background:var(--accent-soft);border-color:var(--accent-b);color:var(--accent)}
      .ch .hb.new{background:var(--lime);border-color:var(--lime-b)}
      .ch .hb.new b,.ch .hb.new small{color:var(--lime-t)}
      .ch .hb .edit{display:none;margin-top:12px;font:400 19px/1.35 var(--mono);color:var(--lime-t)}
      .ch .hb.new .edit{display:block}
    </style>`;
  const hbox = ([t, fn], i, { top, at = "", on = "", crudOn = "", extra = "" }) =>
    `<div class="hb" style="left:${140 + i * 415}px;top:${top}px" ${at} ${on}><b>${t}</b><small>${fn}</small>
      <div class="crud" ${crudOn}><span>C</span><span>R</span><span>U</span><span>D</span></div>${extra}</div>`;

  Deck.add({
    id: "prime-crud",
    section: "talk",
    kind: "a4 ch",
    notes: [
      "The Continual Harness. The harness state lives in the kernel as <code>rlm.harness</code>, and every change is written to disk, so it survives across sessions. Four parts. The prompt: notes added to it.",
      "Sub-agents: their specs.",
      "Skills: Python-backed, with a SKILL.md-style reference.",
      "Memory.",
      "Each of the four has the same surface: create, read, update, delete. <code>list(kind)</code> and <code>get(kind, id)</code> read them back.",
      "The post's own example. The agent calls this on itself, mid-task. That's rung 3: it keeps and edits its harness, not just its code.",
    ],
    html: `${css}${hcss}
      <div class="kicker">Prime Agent · the Continual Harness</div>
      <h2 class="t">Prompt, sub-agents, skills, memory. All editable.</h2>
      ${H4.map((p, i) => hbox(p, i, { top: 310, at: `data-at="${i}"`, crudOn: `data-on="4:on"` })).join("")}
      <div data-at="5">${Deck.code("a4-harness-crud", { size: 25, style: "position:absolute;left:140px;top:610px;width:1640px" })}</div>
      ${prime('data-at="5"')}`,
  });

  Deck.add({
    id: "prime-refine",
    section: "talk",
    kind: "a4 ch rf",
    notes: [
      "<code>/refine</code> is the self-improving step on top of that surface.",
      "It reads the agent's own trajectory: what was tried, what happened.",
      "Then it applies the smallest relevant CRUD edit: one prompt note, one memory, one skill or one sub-agent spec. It doesn't rewrite the whole harness, and the base system prompt stays immutable.",
      "And every refinement is kept in a history, so a bad update can be rolled back by its id. Small edits, reversible. Our ARC agent's one-lesson-per-puzzle step is the same idea, much smaller.",
    ],
    html: `${css}${hcss}
      <style>
        .rf .tj{left:140px;top:320px;width:380px}
        .rf .rq{left:760px;top:320px;width:400px}
        .rf .rq b{font-family:var(--mono)}
        .rf .rb{position:absolute;left:1385px;top:870px}
        .rf .rb .chip{font-size:24px;background:var(--yellow);border-color:var(--yellow-b);color:var(--yellow-t)}
      </style>
      <div class="kicker">Prime Agent · the Continual Harness</div>
      <h2 class="t"><code>/refine</code>: the smallest edit, with rollback</h2>
      <svg class="edges" viewBox="0 0 1920 1080">${arrow}
        <path d="M524 384 L752 384" marker-end="url(#a4-arr)" data-at="1"/>
        <path d="M1164 384 C 1460 384 1580 440 1580 572" marker-end="url(#a4-arr)" data-at="2"/>
      </svg>
      <div class="node tj"><b>trajectory</b><small>what it tried, what happened</small></div>
      <div class="node rq" data-at="1" data-on="1-2:hot"><b>/refine</b><small>one CRUD edit</small></div>
      ${H4.map((p, i) => hbox(p, i, {
        top: 580,
        on: i === 3 ? `data-on="2-2:new"` : "",
        extra: i === 0 ? `<small style="margin-top:12px">base prompt: immutable</small>` : i === 3 ? `<div class="edit">+ one new memory</div>` : "",
      })).join("")}
      <div class="rb" data-at="3"><span class="chip">↶ rollback by id</span></div>
      ${prime()}`,
  });

  Deck.add({
    id: "prime-gate",
    section: "talk",
    kind: "a4 gt",
    notes: [
      "Autonomous mode, which they use for evals. This is the post's example command.",
      "A goal: a persistent objective, with an optional token budget, tracked until the agent calls <code>goal.complete()</code>.",
      "Heartbeats: cron-style messages injected on a fixed interval, for example to check on a sub-agent.",
      "And a gate: a command that must pass before the session may finish. While <code>npm run check</code> fails, it keeps going.",
      "When it passes, it can stop. The agent decides how; you decide what done means.",
    ],
    html: `${css}
      <style>
        .gt .node{left:1120px;width:660px}
        .gt .node small{font-size:22px}
        .gt .node .st{display:block;margin-top:10px;font:500 24px/1.2 var(--sans)}
      </style>
      <div class="kicker">Prime Agent · autonomous mode</div>
      <h2 class="t">Stop only when the gate passes</h2>
      ${Deck.term("terminal", [
        "$ prime-agent \\",
        "    --autonomous \\",
        '    --autonomous-gate "npm run check" \\',
        "    --autonomous-max-turns 20 \\",
        '    "Implement and verify the requested change"',
      ], { size: 27, style: "position:absolute;left:140px;top:300px;width:920px" })}
      <div class="node" style="top:300px" data-at="1"><b>goal</b><small>until goal.complete()</small></div>
      <div class="node" style="top:470px" data-at="2"><b>heartbeats</b><small>a message every N minutes</small></div>
      <div class="node" style="top:640px" data-at="3" data-on="3-3:wait 4:new"><b>gate</b><small>npm run check</small>
        <span class="st" style="color:var(--bad)" data-at="3" data-until="3">✗ fails: keep going</span>
        <span class="st" style="color:var(--lime-t);margin-top:-30px" data-at="4">✓ passes: done</span></div>
      ${prime()}`,
  });

  Deck.add({
    id: "prime-95",
    section: "talk",
    kind: "a4",
    notes: [
      "The result. Opus 5 in Prime Agent: 95.5% on ARC-AGI-3, Best@1, above the ARC-reported human expert baseline of 95.4%. Three runs: 95.0, 95.2, 95.5. (Prime Intellect's own number: check the ARC Prize leaderboard before quoting.)",
      "And with lower overall token use than each model's native harness. Their explanation: it runs functions over data instead of spending tokens reading data with tools. That's code mode again, one rung up.",
    ],
    html: `${css}
      <div class="kicker">Prime Intellect · 5 August 2026</div>
      <h2 class="t">The result: 95.5%, with fewer tokens</h2>
      <div class="shot" data-until="0" style="height:630px" data-zoom='{"0":[0.275,0.31,0.45,0.235]}'>
        <div class="cv">
          <img src="screenshots/prime-agent-arc3-results.webp" alt="ARC-AGI-3 test-time compute and cost scaling: Prime Agent with Opus 5 at 95.5%, 179 of 183">
          <div class="mark" style="left:42.2%;top:34.15%;width:7.2%;height:1.25%"></div>
        </div>
      </div>
      <div class="shot" data-at="1" style="top:440px;height:300px" data-zoom='{"0":[0.27,0.655,0.46,0.135]}'>
        <div class="cv">
          <img src="screenshots/prime-agent-arc3-results.webp" alt="Prime Agent also does so at a lower overall token usage">
          <div class="mark" style="left:31.8%;top:69.3%;width:28.6%;height:3.4%"></div>
        </div>
      </div>
      ${prime()}`,
  });

  // ================================================================ agents write the workflows
  // Left: one workflow you wrote, every task goes through it. Right: the agent writes one per task.
  // The mini graphs stand for the programs from the kernel-library run (fill_by_symmetry, …).
  const MINI = {
    chain: [[[30, 38], [105, 38], [180, 38]], [[0, 1], [1, 2]]],
    branch: [[[30, 38], [105, 18], [105, 58], [180, 38]], [[0, 1], [0, 2], [1, 3], [2, 3]]],
    loop: [[[40, 38], [120, 38], [200, 38]], [[0, 1], [1, 2]], true],
    fork: [[[25, 38], [85, 38], [150, 18], [150, 58], [210, 38]], [[0, 1], [1, 2], [1, 3], [3, 4]]],
    merge: [[[30, 18], [30, 58], [110, 38], [190, 38]], [[0, 2], [1, 2], [2, 3]]],
    long: [[[20, 38], [75, 38], [130, 38], [185, 38]], [[0, 1], [1, 2], [2, 3]]],
  };
  const mini = (shape, cls) => {
    const [pts, edges, loop] = MINI[shape];
    const e = edges.map(([a, b]) => `<line x1="${pts[a][0]}" y1="${pts[a][1]}" x2="${pts[b][0]}" y2="${pts[b][1]}"/>`).join("");
    const l = loop ? `<path d="M${pts[1][0]} ${pts[1][1] - 8} C ${pts[1][0] + 10} -6, ${pts[0][0] - 10} -6, ${pts[0][0]} ${pts[0][1] - 8}"/>` : "";
    const n = pts.map(([x, y]) => `<rect x="${x - 13}" y="${y - 9}" width="26" height="18" rx="5"/>`).join("");
    return `<svg class="mini ${cls}" viewBox="0 0 230 76">${e}${l}${n}</svg>`;
  };
  const ROWS = [430, 530, 630, 730]; // row centres
  const TASKS = ["puzzle 1", "puzzle 2", "puzzle 3", "new game"];
  const SHAPES = ["chain", "branch", "loop", "fork"];
  const MORE = [[830, "puzzle 4", "merge", 0.5], [920, "…", "long", 0.22]];
  Deck.add({
    id: "agents-write-workflows",
    section: "talk",
    kind: "a4 aww",
    notes: [
      "So are we done writing workflows? Remember the two pictures from Act 1. Static workflow: you write one, and every task goes through it. It works on the tasks you planned for.",
      "Then a task you didn't plan for, like a game you've never seen, and it fails.",
      "Not quite. What we just watched is the agent writing workflows. Our ARC agent wrote a new program for every puzzle: fill_by_symmetry, denoise_tile_lattice, ray_if_clear. Prime Agent writes functions over its data. Each one is a little static workflow, made for one task.",
      "And there's no limit on how many. One per task, including the ones nobody's seen yet. So it was never really workflows versus agents. The winner is agents writing workflows. And a harness is a workflow too, which is the next rung.",
    ],
    html: `${css}
      <style>
        .aww .panel{position:absolute;top:300px;height:680px}
        .aww .p1{left:140px;width:700px}
        .aww .p2{left:900px;width:880px}
        .aww .panel>.lbl{position:absolute;left:30px;top:28px;font-size:22px}
        .aww .tsk{position:absolute;width:190px;height:58px;margin-top:-29px;display:flex;align-items:center;justify-content:center;
          font:500 24px/1 var(--sans);color:var(--muted);background:var(--bg);border:1.6px solid var(--rule);border-radius:999px}
        .aww .tsk.unseen{color:var(--ink);border-color:var(--node);border-style:dashed}
        .aww .node b{font-size:30px}
        .aww .node small{font-size:24px;font-family:var(--sans)}
        .aww .wf{left:430px;top:470px;width:240px;height:220px;text-align:center;padding:24px 10px}
        .aww .ag{left:1170px;top:470px;width:170px;height:220px;text-align:center;padding:52px 10px;display:flex;flex-direction:column;justify-content:center}
        .aww .mini{display:block;width:200px;height:66px;margin:10px auto 0;overflow:visible}
        .aww .mini line,.aww .mini path{fill:none;stroke:var(--edge);stroke-width:2.4px}
        .aww .mini rect{fill:var(--bg);stroke-width:2.4px}
        .aww .mini.u rect{stroke:var(--blue-b)}
        .aww .mini.l rect{stroke:var(--lime-b)}
        .aww .card{position:absolute;left:1395px;width:250px;height:80px;margin-top:-40px;border-radius:14px;border:2.4px solid var(--lime-b);background:var(--lime);
          display:flex;align-items:center;justify-content:center}
        .aww .card .mini{margin:0;width:210px;height:70px}
        .aww .tick{position:absolute;width:50px;margin-top:-22px;text-align:center;font-size:44px}
        .aww .more{transition-duration:.6s}
      </style>
      <div class="kicker">&nbsp;</div>
      <h2 class="t" data-until="1">So we're done writing workflows?</h2>
      <h2 class="t" data-at="2">Not quite. The agent writes them now.</h2>
      <div class="panel p1"><span class="lbl">you write one</span></div>
      <div class="panel p2" data-at="2"><span class="lbl">the agent writes one per task</span></div>
      <svg class="edges" viewBox="0 0 1920 1080"><defs><marker id="aww-arr" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="4" markerHeight="4" orient="auto-start-reverse"><path d="M0 0 L10 5 L0 10 z"/></marker></defs>
        ${ROWS.map((y, i) => `<g ${i === 3 ? 'data-at="1"' : ""}>
          <path d="M362 ${y} C 400 ${y}, 395 ${520 + i * 40}, 424 ${520 + i * 40}" marker-end="url(#aww-arr)"/>
          <path d="M674 ${520 + i * 40} C 705 ${520 + i * 40}, 700 ${y}, 730 ${y}" marker-end="url(#aww-arr)"/></g>`).join("")}
        <g data-at="2">${ROWS.map((y, i) => `
          <path d="M1122 ${y} C 1150 ${y}, 1140 ${520 + i * 40}, 1164 ${520 + i * 40}" marker-end="url(#aww-arr)"/>
          <path d="M1344 ${520 + i * 40} C 1370 ${520 + i * 40}, 1362 ${y}, 1389 ${y}" marker-end="url(#aww-arr)" style="transition-delay:${0.3 + i * 0.25}s"/>`).join("")}</g>
        ${MORE.map(([y, , , o]) => `<g data-at="3"><g opacity="${o}">
          <path d="M1122 ${y} C 1150 ${y}, 1140 660, 1164 660" marker-end="url(#aww-arr)"/>
          <path d="M1344 660 C 1370 660, 1362 ${y}, 1389 ${y}" marker-end="url(#aww-arr)"/></g></g>`).join("")}
      </svg>
      ${ROWS.map((y, i) => `<div class="tsk${i === 3 ? " unseen" : ""}" style="left:170px;top:${y}px" ${i === 3 ? 'data-at="1"' : ""}>${TASKS[i]}</div>`).join("")}
      <div class="node user wf"><b>workflow</b><small>you wrote it once</small>${mini("chain", "u")}</div>
      ${ROWS.map((y, i) => `<div class="tick ${i === 3 ? "no" : "ok"}" style="left:740px;top:${y}px" ${i === 3 ? 'data-at="1"' : ""}>${i === 3 ? "✗" : "✓"}</div>`).join("")}
      ${ROWS.map((y, i) => `<div class="tsk${i === 3 ? " unseen" : ""}" style="left:930px;top:${y}px" data-at="2">${TASKS[i]}</div>`).join("")}
      <div class="node hot ag" data-at="2"><b>agent</b><small>writes code</small></div>
      ${ROWS.map((y, i) => `<div class="card" style="top:${y}px;transition-delay:${0.3 + i * 0.25}s" data-at="2">${mini(SHAPES[i], "l")}</div>`).join("")}
      ${ROWS.map((y, i) => `<div class="tick ok" style="left:1665px;top:${y}px;transition-delay:${0.5 + i * 0.25}s" data-at="2">✓</div>`).join("")}
      ${MORE.map(([y, t, s, o], i) => `
        <div class="tsk more" style="left:930px;top:${y}px;transition-delay:${i * 0.3}s;filter:opacity(${o})" data-at="3">${t}</div>
        <div class="card more" style="top:${y}px;transition-delay:${0.2 + i * 0.3}s;filter:opacity(${o})" data-at="3">${mini(s, "l")}</div>`).join("")}`,
  });

  // ================================================================ rung 4: Freehand
  Deck.add({
    id: "rung-4",
    section: "talk",
    kind: "a4",
    notes: [
      "Every fixed timeout, system prompt and tool list in a harness is a step you wrote ahead of time. The harness is the new static workflow. So the next rung up takes the harness away too. Rung 4: the agent decides almost everything. Not just its code and its notes, but how long to wait, what to keep in context, which tools to build. The example is Freehand.",
    ],
    html: `${css}
      <div class="kicker">&nbsp;</div>
      <h2 class="t">Rung 4: the agent decides almost everything</h2>
      ${Deck.ladder({ cur: 4, done: [1, 2, 3], style: "left:140px;top:300px;width:1100px" })}`,
  });

  Deck.add({
    id: "freehand-delete",
    section: "talk",
    kind: "a4",
    notes: [
      "This is the paper behind that answer: Freehand, from Zeng and others at Xi'an Jiaotong, Zhejiang, Fudan and Microsoft Research, December 2026. The big words on the screenshot, \"From Crutch to Cage\", are their title. The experiment: take a frontier model, delete most of the harness (the preset tools, the fixed timeouts, the compaction rules, the long prompt), and see what it does on its own.",
    ],
    html: `${css}
      <div class="kicker">Microsoft Research and others · December 2026</div>
      <h2 class="t">What if you delete most of the harness?</h2>
      <div class="shot light" style="top:290px;height:660px" data-zoom='{"0":[0.24,0.13,0.52,0.42]}'>
        <img src="screenshots/freehand.webp" alt="From Crutch to Cage. Freehand: The Bitter Lesson Comes to Agent Harnesses">
      </div>
      ${freehand()}`,
  });

  Deck.add({
    id: "freehand-presets",
    section: "talk",
    kind: "a4 a4pr",
    notes: [
      "Their point, and the answer to the question: a harness is a static workflow one level up. Every hardcoded setting in it is your guess about tasks you haven't seen yet. Same bitter lesson as Act 1, now for harnesses: the hand-written stuff helps at first, then stops helping, then gets in the way.",
      "Every one of these is a choice the harness makes before it has seen the task: a fixed tool list, a fixed timeout, compaction at a fixed threshold, a long prompt of rules. Each was right for some task. Freehand measures what happens when you hand them back to the model.",
    ],
    html: `${css}
      <style>
        .a4pr h2.big{position:absolute;left:140px;top:330px;font-size:104px;line-height:1.08;max-width:1600px}
        .a4pr .chips{position:absolute;left:140px;top:620px;display:flex;flex-wrap:wrap;gap:16px;max-width:1640px}
        .a4pr .chips .chip{font:400 30px/1 var(--mono);padding:16px 26px}
      </style>
      <div class="kicker">Freehand</div>
      <h2 class="big">Every hardcoded setting is a guess</h2>
      <div class="chips" data-at="1"><span class="chip">20+ preset tools</span><span class="chip">fixed 30 s timeout</span>
        <span class="chip">compact at 90%</span><span class="chip">3,000-word system prompt</span></div>`,
  });

  Deck.add({
    id: "freehand-keeps",
    section: "talk",
    kind: "a4 fk",
    notes: [
      "What Freehand keeps. On the left, mainstream harnesses: Codex, Claude Code, Gemini CLI and others prescribe strategy, execution and memory. On the right, Freehand. First: a short prompt, about 200 words, that only describes how the runtime works. No workflows, no behavioural rules, no reminders.",
      "One shell: a single bash tool. The model sets each command's timeout and builds whatever scripts and tools the task needs.",
      "Its own memory: the conversation history is a file the model can edit, so it prunes stale output when it chooses. No fixed-threshold compaction.",
    ],
    html: `${css}
      <style>.fk h2.t span{display:inline}</style>
      <div class="kicker">Freehand</div>
      <h2 class="t">A short prompt.<span data-at="1"> One shell.</span><span data-at="2"> Its own memory.</span></h2>
      <div class="shot light" style="top:300px;height:600px" data-zoom='{"0":[0.2,0.33,0.6,0.355]}'>
        <div class="cv">
          <img src="screenshots/freehand-what-it-keeps.webp" alt="Mainstream harnesses prescribe strategy, execution, and memory. Freehand returns all three to the model.">
          <div class="mark" data-until="0" style="left:53.5%;top:45.2%;width:7.6%;height:8.8%"></div>
          <div class="mark" data-at="1" data-until="1" style="left:66.6%;top:43.8%;width:6.6%;height:10%"></div>
          <div class="mark" data-at="2" style="left:58%;top:58.8%;width:17%;height:7.6%"></div>
        </div>
      </div>
      ${freehand()}`,
  });

  Deck.add({
    id: "freehand-timeout",
    section: "talk",
    kind: "a4",
    notes: [
      "Case one: Terminal-Bench 4, ctr-optimization, GPT-6-astra. mini-swe-agent has a hard-coded 30-second command timeout. The task needs a long wait for campaign data, so the model polls, 334 polling steps: 403 calls, 60.32M tokens, $70.77.",
      "Freehand lets the model set its own timeout. It waited up to 24 minutes in one call and finished in 42 calls, 0.72M tokens: $2.28.",
    ],
    html: `${css}
      <div class="kicker">Terminal-Bench 4 · ctr-optimization · GPT-6-astra</div>
      <h2 class="t">Fixed 30 s timeout: $70.77.<span data-at="1"> Its own: $2.28.</span></h2>
      <div class="stats">
        <div class="stat lose"><div class="k">Fixed 30 s timeout</div><div class="v">$70.77</div><div class="d">403 calls · 60.32M tokens</div></div>
        <div class="stat win" data-at="1"><div class="k">Its own timeout</div><div class="v">$2.28</div><div class="d">42 calls · 0.72M tokens</div></div>
      </div>
      ${freehand()}`,
  });

  Deck.add({
    id: "freehand-pdf",
    section: "talk",
    kind: "a4",
    notes: [
      "Case two: Agents' Last Exam, sec_10k_financial_parsing. OpenCode's read tool loads a 78-page filing into context at call 3, and every later call re-sends it: 44 calls, 9.09M input tokens, $13.09.",
      "Freehand converts the filings to text on disk and greps for the lines it needs: 27 calls, 1.16M tokens, $2.66. Same final score, 0.915 against 0.914.",
    ],
    html: `${css}
      <div class="kicker">Agents' Last Exam · sec_10k_financial_parsing</div>
      <h2 class="t">Whole PDF in context: $13.09.<span data-at="1"> Grep it: $2.66.</span></h2>
      <div class="shot light" style="top:330px;height:453px" data-zoom='{"0":[0.2,0.66,0.6,0.265]}'>
        <div class="cv">
          <img src="screenshots/freehand-four-cases.webp" alt="the whole PDF, or the lines that matter: OpenCode 9.09M tokens, $13.09; Freehand 1.16M tokens, $2.66">
          <div class="mark" style="left:56.6%;top:80.4%;width:9.9%;height:2.6%"></div>
          <div class="mark" data-at="1" style="left:64.8%;top:85.5%;width:7.6%;height:2.3%"></div>
        </div>
      </div>
      ${freehand()}`,
  });

  Deck.add({
    id: "freehand-refused",
    section: "talk",
    kind: "a4",
    notes: [
      "Case three: Agents' Last Exam, zdock: score and rank ten docking poses on a public protein structure. A benign task. Swap in only Codex's system prompt, over 3,000 words, and the model refuses on the first turn in 10 of 10 runs. The paper notes that prompt has no biosecurity clause.",
      "With Freehand's prompt of about 200 words, the same model completes it in 10 of 10. The rules you write for one situation fire in another.",
    ],
    html: `${css}
      <div class="kicker">Agents' Last Exam · zdock · a benign task</div>
      <h2 class="t">Another harness's prompt: refused 10 of 10</h2>
      <div class="stats low">
        <div class="stat lose"><div class="k">Codex's prompt · 3,000+ words</div><div class="v">10/10</div><div class="d">refused on the first turn</div></div>
        <div class="stat win" data-at="1"><div class="k">Freehand's · about 200 words</div><div class="v">10/10</div><div class="d">completed</div></div>
      </div>
      ${freehand()}`,
  });

  Deck.add({
    id: "freehand-results",
    section: "talk",
    kind: "a4",
    notes: [
      "Across five domains and 11 model settings: highest score in 11 of 11, lowest cost in 11 of 11, against each model's first-party harness (Codex, Claude Code, Gemini CLI).",
      "On average +5.1 points and 49% lower cost than the first-party harness.",
      "Here's GPT-6-astra: Freehand is the red bar, highest score in all five benchmarks, and the cheapest in all five.",
    ],
    html: `${css}
      <h2 class="t">Best on 11 of 11. Cheapest on 11 of 11.</h2>
      <div class="shot light" data-until="1" style="top:330px;height:393px" data-zoom='{"0":[0.2,0.04,0.6,0.23]}'>
        <div class="cv">
          <img src="screenshots/freehand-results.webp" alt="11/11 highest score, 11/11 lowest cost, +5.1 points and -49% cost vs first-party on average">
          <div class="mark" style="left:21.2%;top:15.8%;width:9.6%;height:9%"></div>
          <div class="mark" style="left:34.2%;top:15.8%;width:9.6%;height:9%"></div>
          <div class="mark" data-at="1" style="left:47.4%;top:15.8%;width:14.4%;height:9%"></div>
          <div class="mark" data-at="1" style="left:65.6%;top:15.8%;width:13.6%;height:9%"></div>
        </div>
      </div>
      <div class="shot light" data-at="2" style="top:290px;height:660px" data-zoom='{"0":[0.15,0.29,0.7,0.7]}'>
        <div class="cv">
          <img src="screenshots/freehand-results.webp" alt="GPT-6-astra: Freehand has the highest score and lowest cost on all five benchmarks">
        </div>
      </div>
      ${freehand()}`,
  });

  Deck.add({
    id: "freehand-smaller",
    section: "talk",
    kind: "a4",
    notes: [
      "But not for every model. Same benchmark, only the model changes. On the lower-tier models (GPT-6 Sol, Claude Sonnet 5.5, DeepSeek V4.1 Flash) the first-party harness still wins, by 5.1 to 6.7 points. The paper: \"with lower-tier models the first-party harnesses win again.\"",
      "On the frontier models the order reverses: Freehand leads by 2.5 to 7.6. Smaller models do better with the hand-holding; frontier models do better without it.",
    ],
    html: `${css}
      <h2 class="t">Smaller models still need the hand-holding</h2>
      <div class="shot light" style="top:270px;height:690px" data-zoom='{"0":[0.18,0.228,0.64,0.42]}'>
        <div class="cv">
          <img src="screenshots/freehand-crutch-measured.webp" alt="From crutch to cage, measured: first-party harness helps lower-tier models, hurts frontier models">
          <div class="mark" style="left:21.6%;top:37.7%;width:8.6%;height:3.2%"></div>
          <div class="mark" style="left:56.7%;top:35.9%;width:8.6%;height:3.2%"></div>
          <div class="mark" data-at="1" style="left:35.1%;top:31.7%;width:8.4%;height:3.3%"></div>
          <div class="mark" data-at="1" style="left:70.1%;top:30.3%;width:8.5%;height:3.3%"></div>
        </div>
      </div>
      ${freehand()}`,
  });

  // ================================================================ the slider: better models, more agent
  const LEVELS = [0.04, 0.27, 0.5, 0.73, 0.96]; // knob position for each best rung
  Deck.add({
    id: "more-agent",
    section: "talk",
    kind: "a4 a4ms",
    notes: [
      "So where should you be on the ladder? It depends on the model. With a weak model, a static workflow: you write the steps, it fills in blanks. (Drag the slider if you want to show it live.)",
      "A bit stronger: let it pick a tool per turn.",
      "Stronger: let it write the program. Code mode.",
      "Stronger still: let it keep and edit its code and harness.",
      "Frontier: hand it almost everything. Every model release moves the slider right. But workflows still fit tasks that are predictable, audited, or run on a cheap model. Pick the rung per task, not per company.",
    ],
    html: `${css}
      <style>
        .a4ms .ladder .rung.dim{opacity:.32}
        .a4ms .sl{position:absolute;left:1200px;top:420px;width:580px}
        .a4ms .sl .lbl{display:block;margin-bottom:34px}
        .a4ms .track{position:relative;height:16px;border-radius:999px;background:var(--raised);border:1.6px solid var(--rule);cursor:pointer;touch-action:none}
        .a4ms .track:before{content:"";position:absolute;inset:-24px 0}
        .a4ms .fill{position:absolute;left:0;top:-1.6px;bottom:-1.6px;border-radius:999px;background:var(--accent-soft);border:1.6px solid var(--accent-b);transition:width .5s var(--ease)}
        .a4ms .knob{position:absolute;top:50%;width:48px;height:48px;margin:-24px 0 0 -24px;border-radius:999px;background:var(--accent);
          box-shadow:0 0 0 8px var(--accent-soft);transition:left .5s var(--ease)}
        .a4ms .ends{display:flex;justify-content:space-between;margin-top:30px;font:400 26px/1 var(--sans);color:var(--muted)}
        .a4ms .best{margin-top:60px;font:400 30px/1.3 var(--sans);color:var(--muted)}
        .a4ms .best b{color:var(--accent);font-weight:500}
        .a4ms .dragging .knob,.a4ms .dragging .fill{transition:none}
      </style>
      <div class="kicker">&nbsp;</div>
      <h2 class="t">Better models, more agent</h2>
      ${Deck.ladder({ cur: null, style: "left:140px;top:290px;width:960px" })}
      <div class="sl">
        <span class="lbl">model strength</span>
        <div class="track"><div class="fill"></div><div class="knob"></div></div>
        <div class="ends"><span>weaker</span><span>frontier</span></div>
        <div class="best">best rung: <b class="bn">0</b></div>
      </div>`,
    onStep(el, k) {
      const track = el.querySelector(".track");
      const set = (pos) => {
        pos = Math.max(0, Math.min(1, pos));
        const best = Math.round(pos * 4);
        el.querySelector(".knob").style.left = pos * 100 + "%";
        el.querySelector(".fill").style.width = pos * 100 + "%";
        el.querySelector(".bn").textContent = best;
        el.querySelectorAll(".rung").forEach((r) => {
          const n = +r.dataset.rung;
          r.classList.toggle("cur", n === best);
          r.classList.toggle("done", n < best && n > 0);
          r.classList.toggle("dim", n > best);
        });
      };
      if (!el._a4drag) {
        el._a4drag = true;
        const at = (e) => { const r = track.getBoundingClientRect(); set((e.clientX - r.left) / r.width); };
        track.addEventListener("pointerdown", (e) => {
          track.setPointerCapture(e.pointerId); el.classList.add("dragging"); at(e); e.stopPropagation();
        });
        track.addEventListener("pointermove", (e) => { if (track.hasPointerCapture(e.pointerId)) at(e); });
        track.addEventListener("pointerup", () => el.classList.remove("dragging"));
        track.addEventListener("click", (e) => e.stopPropagation());
      }
      set(LEVELS[Math.min(k, 4)]);
    },
  });
})();
