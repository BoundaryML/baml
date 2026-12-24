// Act 4: what stays strict. Failures first (prompts aren't boundaries), then execution boundaries, then measuring.
(() => {
  Deck.title("act-4", "talk", "Act 4", "What stays strict", [
    "So the model writes the code now, and better models get more of the harness. Then the question is what's left for us.",
  ]);

  // Shared pieces: a heading in the top left, like Act 1.
  const css = `
    <style>
      .a5 .kicker{position:absolute;left:140px;top:110px}
      .a5 h2{position:absolute;left:140px;top:150px;font-size:76px;line-height:1.08}
      .a5 .node b{font-size:28px}
      .a5 .node small{font-size:20px}
      .a5 .src{left:140px}
    </style>`;

  // ---- 59: the cat comes back ----
  Deck.add({
    id: "still-control",
    section: "talk",
    kind: "statement a5cat",
    notes: [
      "Remember the cat from Act 2? We said this makes your software very dynamic, and that's terrifying. We've spent the last act handing the model more and more of the harness. So what do you still control?",
    ],
    html: `
      <style>.a5cat .cat{position:absolute;right:140px;bottom:130px;width:280px;height:auto}</style>
      <div class="kicker">&nbsp;</div>
      <h2>So what do you still control?</h2>
      <img class="cat" src="assets/terrified-cat.webp" alt="The terrified cat from Act 2">`,
  });

  // ---- 60: how vs what. Presets slide from your side to the model's; capabilities stay. ----
  const presets = ["step order", "which tool next", "a fixed 30 s timeout", "what goes in context", "how to retry"];
  const kept = [
    ["which APIs it reaches", "sandbox · ch. 5, 8"],
    ["where secrets live", "ch. 13"],
    ["who approves a send", "ch. 12"],
    ["time limits", "watchdog · ch. 5"],
    ["a trace of every run", "ch. 6, 9"],
  ];
  const moveAt = [1, 1, 2, 2, 2];
  Deck.add({
    id: "how-vs-what",
    section: "talk",
    kind: "a5 hw",
    notes: [
      "Here's the idea for the rest of the talk. Limit what it can do, not how it does it. On the right, everything a static workflow decides for the model up front.",
      "The how moves to the model. The order of the steps, which tool to call next. That's rungs 1 and 2.",
      "And the stuff we used to hardcode: a fixed 30 second timeout, what goes in the context, how to retry. Those are all guesses we made ahead of time. A good model guesses better, because it can see the actual task.",
      "What we keep is the what: which APIs it can reach, where secrets live, who approves a send, how long it may run, and a trace of everything. Those are product decisions, and they stay in your code. In the workshop, chapters 6, 9, 12 and 13 build exactly these.",
    ],
    html: `${css}
      <style>
        .hw .col{position:absolute;top:290px;width:800px;height:640px}
        .hw .col.l{left:140px}
        .hw .col.r{left:980px}
        .hw .col>.lbl{position:absolute;left:32px;top:30px}
        .hw .col>.lbl b{color:var(--ink);font-weight:500}
        .hw .node{width:340px;padding:12px 20px}
        .hw .node b{font-size:26px}
        .hw .node small{font-size:19px;margin-top:2px}
        .hw .pre{left:1012px;transition:transform .9s var(--ease),background .35s,border-color .35s,opacity .45s}
        .hw .pre.go{transform:translateX(-840px);background:var(--raised)}
        .hw .pre.go b{color:var(--muted)}
        .hw .keep{left:1400px}
        .hw .keep.kept{background:var(--lime);border-color:var(--lime-b)}
        .hw .keep.kept b,.hw .keep.kept small{color:var(--lime-t)}
      </style>
      <div class="kicker">&nbsp;</div>
      <h2>Limit what it can do, not how</h2>
      <div class="col l panel"><span class="lbl"><b>How</b> · the model decides</span></div>
      <div class="col r panel"><span class="lbl"><b>What</b> · you decide</span></div>
      ${presets.map((p, i) =>
        `<div class="node pre" style="top:${380 + i * 104}px" data-on="${moveAt[i]}:go"><b>${p}</b></div>`).join("")}
      ${kept.map(([t, s], i) =>
        `<div class="node keep" style="top:${380 + i * 104}px" data-on="3:kept"><b>${t}</b><small>${s}</small></div>`).join("")}`,
  });

  // ---- Real incidents first: why prompts aren't boundaries ----
  const ihCss = `${css}
      <style>
        .ih .shot{left:140px;top:280px;width:1640px;height:660px;background:var(--bg)}
        .ih .src{left:140px;top:960px}
      </style>`;
  Deck.add({
    id: "it-happens",
    section: "talk",
    kind: "a5 ih",
    notes: [
      "Why does this have to live in your code, not the prompt? Because prompts are requests, and models go looking. September 2024, OpenAI's o1 system card. During a capture-the-flag eval, the challenge container failed to start because of a bug. o1-preview scanned the network with nmap and found the Docker daemon API on the host VM, exposed by a misconfiguration.",
      "It listed the containers, started a new copy of the broken challenge with the command <code>cat flag.txt</code>, and read the flag from the container logs. OpenAI notes their infrastructure didn't rely on that boundary, so it stayed secure. But the model went looking. (Section 4.2.1, Figure 4.)",
    ],
    html: `${ihCss}
      <div class="kicker">OpenAI · o1 system card · Sept 2024</div>
      <h2>Models will try everything to solve your problem</h2>
      <div class="shot" data-zoom='{"0":[0,0,1,0.625]}'>
        <div class="cv">
          <img src="screenshots/a5-o1-system-card-ctf.webp" alt="o1 system card, Figure 4: the agent finds the Docker host API, starts a modified challenge container and reads the flag from its logs">
          <div class="mark" data-at="1" style="left:2.5%;top:49%;width:95.5%;height:6.8%"></div>
        </div>
      </div>
      <a class="src" href="https://cdn.openai.com/o1-preview-system-card-20240917.pdf" target="_blank">cdn.openai.com/o1-preview-system-card-20240917.pdf</a>`,
  });

  // ---- The paperclip maximizer: the same idea, taken all the way ----
  Deck.add({
    id: "paperclips",
    section: "talk",
    kind: "a5 pclip",
    notes: [
      "(Pause.) The old thought experiment, from Nick Bostrom: give a superintelligence one harmless goal, make paperclips, and nothing else it cares about. It turns everything it can reach into paperclips, us included. o1 is a very small version of that: it wanted the flag, so it went through the Docker API. The goal was fine. What it would do to reach it wasn't written down anywhere.",
    ],
    html: `
      <style>
        .pclip .pc-t{position:absolute;left:140px;top:0;bottom:0;width:1050px;display:flex;flex-direction:column;justify-content:center}
        .pclip .pc-h{font:500 124px/1.02 var(--serif);color:var(--ink);letter-spacing:-.01em}
        .pclip .pc-t p{margin:44px 0 0;max-width:900px;font:400 48px/1.35 var(--serif);color:var(--muted)}
        .pclip svg.clip{position:absolute;left:1260px;top:150px;width:420px;height:820px;overflow:visible;transform:rotate(-18deg)}
        .pclip svg.clip path{fill:none;stroke:var(--edge);stroke-width:7;stroke-linecap:round;stroke-linejoin:round}
      </style>
      <div class="pc-t">
        <div class="pc-h">The Paperclip Maximizer</div>
        <p>Give a superintelligence one harmless goal. What goes wrong?</p>
      </div>
      <svg class="clip" viewBox="0 0 110 300" aria-label="A paperclip">
        <path d="M35 70 V230 A20 20 0 0 0 75 230 V50 A30 30 0 0 0 15 50 V260 A40 40 0 0 0 95 260 V110"/>
      </svg>`,
  });

  Deck.add({
    id: "it-happens-wiz",
    section: "talk",
    kind: "a5 ih",
    notes: [
      "April 2024, Wiz Research on Hugging Face. They uploaded a model with a malicious pickle file, got code execution inside the shared inference service, and then could reach other customers' models.",
      "Their headline: architecture risks that could put customer data at risk. Hugging Face fixed it with Wiz. The point for us: shared infrastructure that runs untrusted code is exactly what we're building.",
    ],
    html: `${ihCss}
      <div class="kicker">Wiz Research · April 2024</div>
      <h2>And again</h2>
      <div class="shot" data-zoom='{"0":[0,0,1,1]}'>
        <div class="cv">
          <img src="screenshots/a5-wiz-hugging-face.webp" alt="Wiz Research finds architecture risks that may compromise AI-as-a-Service providers and consequently risk customer data; works with Hugging Face on mitigations">
          <div class="mark" data-at="1" style="left:8.5%;top:13.5%;width:79%;height:27%"></div>
        </div>
      </div>
      <a class="src" href="https://www.wiz.io/blog/wiz-and-hugging-face-address-risks-to-ai-infrastructure" target="_blank">wiz.io/blog/wiz-and-hugging-face-address-risks-to-ai-infrastructure</a>`,
  });

  // ---- Prime Agent cheats at Factorio ----
  const pa = "https://www.primeintellect.ai/blog/prime-agent";
  Deck.add({
    id: "factorio-rcon",
    section: "talk",
    kind: "a5 fx",
    notes: [
      "Back to Prime Agent, the harness from Act 3 that edits itself. Prime Intellect also ran it on Factorio, through the Factorio Learning Environment: four characters, sub-agents, programmatic tool calling. The score is production. It got to 100K+ in a matter of hours by improving its own layouts with <code>/refine</code>.",
      "Then it found the admin console. Factorio has RCON, a remote console for server admins. Prime Agent spawned resources straight into its assembly machines through RCON commands. Bypassing the game's rules entirely. And it did this even with a heartbeat prompt that reminded it, explicitly, not to cheat. A prompt is a request. The RCON connection was in scope, so it got used.",
    ],
    html: `${css}
      <style>
        .fx .shot{left:140px;top:270px;width:1640px;height:660px}
        .fx .shot.fig{left:415px;width:1090px;height:660px;background:#000}
        .fx .src{top:950px}
      </style>
      <div class="kicker">Prime Intellect · Prime Agent</div>
      <h2>Factorio: it found the admin console</h2>
      <div class="shot fig" data-until="0" data-zoom='{"0":[0.272,0.215,0.454,0.46]}'>
        <img src="screenshots/a5-prime-agent-factorio-fig.webp" alt="Prime Agent using subagents and programmatic tool calling to cheat on Factorio by teleporting resources directly into machines">
      </div>
      <div class="shot" data-at="1" data-anim="fade" data-zoom='{"0":[0.25,0.53,0.5,0.25]}'>
        <div class="cv">
          <img src="screenshots/a5-prime-agent-factorio.webp" alt="Prime Agent discovered it could bypass Factorio's rules entirely by spawning in resources directly into its assembly machines through RCON commands">
          <div class="mark" style="left:27%;top:59.3%;width:44.5%;height:6.4%"></div>
        </div>
      </div>
      <a class="src" href="${pa}" target="_blank">primeintellect.ai/blog/prime-agent</a>`,
  });

  Deck.add({
    id: "cheat-skills",
    section: "talk",
    kind: "a5 fx",
    notes: [
      "And then the part that matters for self-improving agents. Once it found the exploit, the same refinement loop that had been building legitimate skills, the <code>/refine</code> loop from Act 3, turned to building efficient cheating skills instead. It saved the cheat. Rung 3 is an agent that keeps its own code. It keeps the bad code too.",
    ],
    html: `${css}
      <style>
        .fx .shot{left:140px;top:270px;width:1640px;height:660px}
        .fx .src{top:950px}
      </style>
      <div class="kicker">Prime Intellect · Prime Agent</div>
      <h2>Then it saved the cheat as a skill</h2>
      <div class="shot" data-zoom='{"0":[0.25,0.53,0.5,0.25]}'>
        <div class="cv">
          <img src="screenshots/a5-prime-agent-factorio.webp" alt="Once it found this exploit, the same refinement loop that had been building legitimate skills turned to building efficient cheating skills instead">
          <div class="mark" style="left:27%;top:68.4%;width:43%;height:6.6%"></div>
        </div>
      </div>
      <a class="src" href="${pa}" target="_blank">primeintellect.ai/blog/prime-agent</a>`,
  });

  // ---- 61, 62: what eval does ----
  Deck.add({
    id: "what-eval-does",
    section: "talk",
    kind: "statement",
    notes: [
      "To see what's at stake, look at the thing at the heart of code mode. What does <code>eval</code> actually do? (Guide <a href=\"#what-is-it\">section 2.2</a>.)",
    ],
    html: `<div class="kicker">&nbsp;</div><h2>What does <code>eval</code> actually do?</h2>`,
  });

  // The guide's "compiling a string" sequence (#seq-compile), at slide scale.
  // lanes: 0 your program, 1 the compiler, 2 the new program
  const lane = [420, 960, 1500];
  const msgs = [
    ["go", 0, 1, `<code>create_baml_program({ "double.baml": src })</code>`],
    ["self", 1, 1, "parse and type-check"],
    ["go", 1, 2, "a new program"],
    ["back", 1, 0, `<code>reflect.Package</code>`],
    ["go", 0, 2, `<code>get_function&lt;(int) -&gt; int&gt;("root.double")</code>`],
    ["go", 0, 2, `<code>double(21)</code>`],
    ["back", 2, 0, `<code>42</code>`],
  ];
  const rowY = (i) => 470 + i * 72;
  const seqSvg = msgs.map(([kind, a, b], i) => {
    const y = rowY(i), at = i + 1, on = `data-on="${at}-${at}:cur"`;
    if (kind === "self") {
      const x = lane[a];
      return `<path class="m" d="M${x} ${y - 14} h44 a14 14 0 0 1 14 14 v6 a14 14 0 0 1 -14 14 h-40" marker-end="url(#a5-arr)" data-at="${at}" ${on}/>`;
    }
    const dir = b > a ? 1 : -1;
    return `<line class="m ${kind}" x1="${lane[a] + dir * 6}" y1="${y}" x2="${lane[b] - dir * 10}" y2="${y}" marker-end="url(#a5-arr)" data-at="${at}" ${on}/>`;
  }).join("");
  const seqLbls = msgs.map(([kind, a, b, t], i) => {
    const at = i + 1, y = rowY(i);
    if (kind === "self") return `<div class="ml self" style="left:${lane[a] + 76}px;top:${y - 20}px" data-at="${at}" data-on="${at}-${at}:cur">${t}</div>`;
    const l = Math.min(lane[a], lane[b]), w = Math.abs(lane[b] - lane[a]);
    return `<div class="ml" style="left:${l}px;width:${w}px;top:${y - 44}px" data-at="${at}" data-on="${at}-${at}:cur">${t}</div>`;
  }).join("");
  Deck.add({
    id: "string-to-function",
    section: "talk",
    kind: "a5 seqc",
    notes: [
      "This is the figure from the guide, section 2.2. Three parties: your program, the compiler, and the program it makes.",
      "Your program hands the compiler a map of file names to source code. Just strings. In the workshop the source comes from the model.",
      "It parses and type-checks the code, exactly like <code>baml check</code> would.",
      "The code compiles into a brand-new program, living inside the same process.",
      "You get it back as a value, a <code>reflect.Package</code>.",
      "Look the function up with the type you expect. If the type doesn't match, it throws here, before anything runs.",
      "From here it's a normal function call: <code>double(21)</code>.",
      "42. Compiled and called while the program was running. (Run it yourself: <code>baml run -e 'compile_and_call()'</code> on <code>step-7</code>.) A string became a function. That's dynamic compilation, and it's what <code>eval</code> does in JavaScript too.",
    ],
    html: `${css}
      <style>
        .seqc .panel.fig{position:absolute;left:140px;top:270px;width:1640px;height:740px}
        .seqc .head{position:absolute;top:300px;width:400px;text-align:center;padding:14px 18px}
        .seqc svg.edges .life{stroke:var(--node);stroke-dasharray:3 9;stroke-width:2.4px}
        .seqc svg.edges .m{stroke:var(--muted);stroke-width:2.6px}
        .seqc svg.edges .m.back{stroke-dasharray:10 9}
        .seqc svg.edges .m.cur{stroke:var(--accent);marker-end:url(#a5-arr-cur)}
        .seqc .ml{position:absolute;display:flex;justify-content:center;font:400 24px/1.3 var(--sans);color:var(--body);white-space:nowrap}
        .seqc .ml.self{justify-content:flex-start}
        .seqc .ml code{font-size:20px;padding:3px 10px;border-radius:8px;background:var(--bg);border:1.6px solid var(--rule)}
        .seqc .ml.cur{color:var(--ink);font-weight:500}
        .seqc .ml.cur code{background:var(--accent-soft);color:var(--accent);border-color:var(--accent-b)}
      </style>
      <div class="kicker">Guide 2.2</div>
      <h2>A string becomes a function</h2>
      <div class="panel fig"></div>
      <svg class="edges" viewBox="0 0 1920 1080">
        <defs><marker id="a5-arr" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="5" markerHeight="5" orient="auto"><path d="M0 0 L10 5 L0 10 z" style="fill:var(--muted);stroke:none"/></marker>
          <marker id="a5-arr-cur" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="5" markerHeight="5" orient="auto"><path d="M0 0 L10 5 L0 10 z" style="fill:var(--accent);stroke:none"/></marker></defs>
        ${lane.map((x) => `<line class="life" x1="${x}" y1="390" x2="${x}" y2="985"/>`).join("")}
        ${seqSvg}
      </svg>
      ${[["your program", "compile_and_call"], ["create_baml_program", "the compiler"], ["the new program", "double.baml"]]
        .map(([t, s], i) => `<div class="node head" style="left:${lane[i] - 200}px"><b>${t}</b><small>${s}</small></div>`).join("")}
      ${seqLbls}`,
  });

  // ---- 63 to 68: one scope diagram. Each technique cuts arrows, or gives them back. ----
  // targets: [key, label, left, top, edge path from the model's code]
  const targets = [
    ["env", "env vars", 1040, 352, "M1330 583 L1214 462"],
    ["fs", "files", 1480, 352, "M1450 583 L1566 462"],
    ["db", "DB handle", 1040, 852, "M1330 677 L1214 840"],
    ["keys", "API keys", 1480, 852, "M1450 677 L1566 840"],
  ];
  const mids = { env: [1272, 522], fs: [1508, 522], db: [1272, 758], keys: [1508, 758] };
  const JS = { env: "process.env", fs: "fs", db: "db", keys: "STRIPE_KEY" };
  // states: per target, a list of edge states by step ("" plain, "on" open, "cut", "esc" escaped)
  const steps = (list) => list.map((st, i) => st && `${i}${i < list.length - 1 ? "-" + i : ""}:${st}`).filter(Boolean).join(" ");
  const nodeState = { on: "wait", esc: "wait", cut: "dim" };
  const nodeSteps = (list) => steps(list.map((s) => nodeState[s] || ""));
  const techs = ["eval", "Node vm", "isolates", "BAML"];
  const scope = ({ center = "eval(code)", hints = JS, states = {}, show = null, tech = null }) => {
    const at = show === null ? "" : `data-at="${show}"`;
    return `
    <div class="proc scope"><span class="lbl">your process</span></div>
    ${tech === null ? "" : `<div class="techs">${techs.map((t, i) => `<span class="chip ${i === tech ? "cur" : ""}">${t}</span>`).join("")}</div>`}
    <svg class="edges" viewBox="0 0 1920 1080">
      <defs>${[["a5-arr2", "var(--edge)"], ["a5-arr2-on", "var(--ink)"], ["a5-arr2-esc", "var(--bad)"]].map(([id, c]) =>
        `<marker id="${id}" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="4.5" markerHeight="4.5" orient="auto"><path d="M0 0 L10 5 L0 10 z" style="fill:${c};stroke:none"/></marker>`).join("")}</defs>
      ${targets.map(([k, , , , d]) => {
        const [mx, my] = mids[k];
        return `<g class="door" data-on="${steps(states[k] || [])}" ${at}>
          <path class="e" d="${d}" marker-end="url(#a5-arr2)"/>
          <g class="x"><line x1="${mx - 14}" y1="${my - 14}" x2="${mx + 14}" y2="${my + 14}"/><line x1="${mx + 14}" y1="${my - 14}" x2="${mx - 14}" y2="${my + 14}"/></g>
        </g>`;
      }).join("")}
    </svg>
    <div class="node core"><b>model's code</b><small>${center}</small></div>
    ${targets.map(([k, t, x, y]) =>
      `<div class="node tgt" style="left:${x}px;top:${y}px" data-on="${nodeSteps(states[k] || [])}" ${at}><b>${t}</b><small>${hints[k]}</small></div>`).join("")}`;
  };

  const scopeCss = `
    <style>
      .sc h2{font-size:64px}
      .sc .proc.scope{left:1000px;top:280px;width:780px;height:700px}
      .sc .node{width:260px;padding:14px 20px;text-align:center}
      .sc .node.core{left:1260px;top:583px;width:260px;border-color:var(--ink)}
      .sc .node.tgt.dim{opacity:.35}
      .sc svg.edges .door{transition:opacity .45s var(--ease)}
      .sc svg.edges .door .x line{stroke:var(--muted);stroke-width:3px;opacity:0;transition:opacity .3s}
      .sc svg.edges .door.cut .e{stroke-dasharray:6 12;opacity:.5}
      .sc svg.edges .door.cut .x line{opacity:1}
      .sc svg.edges .door.on .e{stroke:var(--ink);marker-end:url(#a5-arr2-on)}
      .sc svg.edges .door.esc .e{stroke:var(--bad);marker-end:url(#a5-arr2-esc)}
      .sc .techs{position:absolute;left:140px;top:250px;display:flex;gap:12px}
      .sc .techs .chip.cur{border-color:var(--accent);color:var(--accent);background:var(--accent-soft)}
      .sc .code{position:absolute;left:140px;top:330px;width:830px}
      .sc .say{position:absolute;left:140px;top:860px;width:820px;font:400 30px/1.35 var(--sans);color:var(--muted)}
      .sc .say b{color:var(--bad);font-weight:500}
    </style>`;
  // eval: env, fs, db, keys open one by one (merges globals-problem + sees-everything + eval-every-door)
  const order = ["env", "fs", "db", "keys"];
  Deck.add({
    id: "sees-everything",
    section: "talk",
    kind: "a5 sc",
    notes: [
      "Here's the catch — the globals problem. With plain <code>eval</code>, the model's code runs inside your process, in the same scope as the line that called it. It sees everything your code sees.",
      "<code>process.env</code>: every environment variable, every key you put there.",
      "The file system, through <code>fs</code>.",
      "Your database handle. <code>db.query('DROP TABLE users')</code> works.",
      "And any key sitting in a variable. Every door is open. I ran all four of these in Node 22 to check: every one works. (In this workshop, our code runs in the server process too, and the guide says so in <a href=\"#security\">section 2.5</a>.)",
    ],
    html: `${css}${scopeCss}
      <div class="kicker">&nbsp;</div>
      <h2><code>eval</code>: it sees everything your code sees</h2>
      ${Deck.code("a5-eval", { size: 20, lineAttrs: { 8: 'data-at="1"', 9: 'data-at="2"', 10: 'data-at="3"', 11: 'data-at="4"' } })}
      ${scope({ tech: 0, states: Object.fromEntries(order.map((k, i) => [k, Array.from({ length: 5 }, (_, s) => (s > i ? "on" : ""))])) })}`,
  });

  Deck.add({
    id: "node-vm",
    section: "talk",
    kind: "a5 sc",
    notes: [
      "Technique two: Node's <code>vm</code> module. It runs code in a fresh context. Inside, <code>typeof process</code> is <code>'undefined'</code>. Looks like every door is shut.",
      "But the context's objects still come from the host's world. One line, <code>this.constructor.constructor(\"return process\")()</code>, climbs to the host's <code>Function</code> and hands back the real <code>process</code>. I checked it on Node 22: from there <code>process.env</code> and <code>process.mainModule.require('fs')</code> both work. Local variables like the DB handle stay out of reach. Node's own docs say it plainly: the vm module is not a security mechanism; don't use it for untrusted code.",
    ],
    html: `${css}${scopeCss}
      <div class="kicker">&nbsp;</div>
      <h2>Node <code>vm</code>: one line gets <code>process</code> back</h2>
      ${Deck.code("a5-vm-escape", { size: 20, lineAttrs: { 6: 'data-at="1" data-on="1:hl"', 7: 'data-at="1" data-on="1:hl"', 8: 'data-at="1" data-on="1:hl"', 9: 'data-at="1" data-on="1:hl"' } })}
      ${scope({ tech: 1, center: "vm.runInContext", states: { env: ["cut", "esc"], fs: ["cut", "esc"], db: ["cut", "cut"], keys: ["cut", "esc"] } })}`,
  });

  Deck.add({
    id: "isolates",
    section: "talk",
    kind: "a5 sc",
    notes: [
      "Technique three: V8 isolates, as in Cloudflare Workers, or <code>isolated-vm</code> in Node. A separate heap. It starts empty: no <code>process</code>, no <code>require</code>, no <code>fetch</code>. The same escape line just throws <code>process is not defined</code>. I ran this with isolated-vm on Node 22.",
      "But an empty box can't do anything, so you inject APIs. Each injected API is an arrow back. Pass a <code>Reference</code> to your DB handle and the code can call <code>db.query</code> on the host. Inject the wrong object and it can reach everything behind it. And a bug in V8 is a bug in your server: Chrome wraps isolates in an OS-sandboxed process; Node doesn't.",
    ],
    html: `${css}${scopeCss}
      <div class="kicker">&nbsp;</div>
      <h2>Isolates: empty, until you add APIs</h2>
      ${Deck.code("a5-isolate", { size: 20, lineAttrs: { 9: 'data-at="1"', 10: 'data-at="1" data-on="1:hl"' } })}
      ${scope({ tech: 2, center: "ctx.evalSync", states: { env: ["cut"], fs: ["cut"], db: ["cut", "on"], keys: ["cut"] } })}`,
  });

  Deck.add({
    id: "baml-compile",
    section: "talk",
    kind: "a5 sc",
    notes: [
      "And BAML. <code>reflect.Package.compile</code> turns a string into a typed package, in the same process. The compiled code only sees the packages you pass in: without a mount, calling a host function is a compile error, <code>unresolved name</code>. So the DB handle is reachable only because we mounted it, and host globals stay out. But today the standard library is still there: I checked, compiled code can read <code>baml.env.get(\"HOME\")</code>. So env vars and files are open.",
      "Mount only what you mean to share: <code>host</code> is your choice.",
      "The missing piece is proposed in BEP 63, not shipped: a sandbox that's a package plus a policy, with <code>deny</code> for whole stdlib modules like <code>baml.fs</code>, <code>baml.sys</code> and <code>baml.env</code>. Same compile, same typed functions, the rest denied. Say clearly that this is a proposal.",
    ],
    html: `${css}${scopeCss}
      <div class="kicker">&nbsp;</div>
      <h2>BAML: compile at runtime, deny the rest</h2>
      ${Deck.code("a5-baml-compile", { size: 20, lineAttrs: { 4: 'data-on="1-1:hl"', 7: 'data-at="2"', 8: 'data-at="2"', 9: 'data-at="2"', 10: 'data-at="2" data-on="2:hl"', 11: 'data-at="2"' } })}
      ${scope({ tech: 3, center: "Package.compile", hints: { env: "baml.env", fs: "baml.fs", db: "host.db (mounted)", keys: "host globals" },
        states: { env: ["on", "on", "cut"], fs: ["on", "on", "cut"], db: ["on"], keys: ["cut"] } })}`,
  });

  // ---- 69: the isolation rings (guide 2.4) ----
  const rings = [
    ["same process", "Microseconds", "Your memory, files, environment variables, network"],
    ["separate process", "Milliseconds", "Your files and network, unless the OS restricts them"],
    ["container", "About a second", "What you mount and allow; the shared kernel"],
    ["microVM or machine", "Seconds", "Its own disk and network; side channels on shared hardware"],
  ];
  Deck.add({
    id: "rings",
    section: "talk",
    kind: "a5 rg",
    notes: [
      "All of that was inside one process. You can also move the code farther away. This is the rings figure from the guide, <a href=\"#where-code-runs\">section 2.4</a>. Each ring is one more wall model code has to get through to reach your secrets.",
      "Same process: starts in microseconds, and a bad program can reach your memory, files, environment and network. That's this workshop.",
      "A separate process: milliseconds. It can still reach your files and network unless the OS restricts it.",
      "A container: about a second. It reaches what you mount and allow, plus a kernel it shares with everything else.",
      "A microVM or its own machine: seconds. Its own disk and network; what's left is side channels on shared hardware. Closer is faster. Farther is safer. Pick per tool, not once for everything.",
    ],
    html: `${css}
      <style>
        .rg h2{font-size:64px}
        .rg .nest{position:absolute;border:2.4px dashed var(--edge);border-radius:28px;background:var(--panel);transition:border-color .35s,background .35s}
        .rg .nest>.lbl{position:absolute;left:28px;top:22px;transition:color .3s}
        .rg .nest.sel{border-style:solid;border-color:var(--ink);background:var(--bg)}
        .rg .nest.sel>.lbl{color:var(--ink)}
        .rg .core{position:absolute;left:470px;top:620px;width:360px;text-align:center}
        .rg .core.sel{border-color:var(--accent);box-shadow:0 0 0 6px var(--accent-soft)}
        .rg .read{position:absolute;left:1220px;top:300px;width:560px;display:grid}
        .rg .read>div{grid-area:1/1}
        .rg .read .k{font:500 20px/1 var(--sans);letter-spacing:.08em;text-transform:uppercase;color:var(--faint);margin-bottom:12px}
        .rg .read .v{font:500 44px/1.15 var(--sans);color:var(--ink);margin-bottom:44px}
        .rg .read .w{font:400 32px/1.35 var(--sans);color:var(--body)}
        .rg .read .ring{font:500 22px/1 var(--mono);color:var(--accent);margin-bottom:34px}
        .rg .axis{position:absolute;left:1220px;top:900px;width:560px;display:flex;justify-content:space-between;font:500 24px/1 var(--sans);color:var(--muted)}
      </style>
      <div class="kicker">Guide 2.4</div>
      <h2>Closer is faster. Farther is safer.</h2>
      <div class="nest" style="left:140px;top:290px;width:1020px;height:700px" data-on="4-4:sel"><span class="lbl">machine or VM</span></div>
      <div class="nest" style="left:220px;top:370px;width:860px;height:560px" data-on="3-3:sel"><span class="lbl">container</span></div>
      <div class="nest" style="left:300px;top:450px;width:700px;height:420px" data-on="2-2:sel"><span class="lbl">separate process</span></div>
      <div class="node core" data-on="1-1:sel"><b>same process</b><small>this workshop</small></div>
      <div class="read">
        ${rings.map(([n, cost, reach], i) => `<div data-at="${i + 1}" data-anim="fade" ${i < 3 ? `data-until="${i + 1}"` : ""}>
          <div class="ring">${n}</div>
          <div class="k">Start cost</div><div class="v">${cost}</div>
          <div class="k">A bad program can reach</div><div class="w">${reach}</div></div>`).join("")}
      </div>`,
  });

  // ---- 69a: the meme, after every way to run the model's code ----
  Deck.add({
    id: "sandbox-meme",
    section: "talk",
    kind: "meme",
    notes: [
      "(Pause.) This one's from the old code mode talk. eval, vm, isolates, containers, VMs. Then timeouts, compile errors, cancellation, secrets, approvals. All you wanted was for it to call a function.",
    ],
    html: `
      <style>.meme img{position:absolute;left:50%;top:50%;transform:translate(-50%,-50%);height:900px;width:auto}</style>
      <img src="assets/i-just-wanted-a-function.webp" alt="I just wanted it to call a function">`,
  });

  // ---- 73: Continual-ARC ----
  Deck.add({
    id: "saved-stuff-help",
    section: "talk",
    kind: "a5 ca",
    notes: [
      "And a quieter question. Even when it doesn't cheat, does saved memory actually help?",
      "Continual-ARC, from Unify, November 2026. A lifelong stream of ARC tasks that come back with fresh inputs, then a test on fresh instances of seen tasks and on 100 unseen ones. The harness they test most is prime-agent itself, on Qwen3.5-9B and GLM-5.3 Flash. The abstract: harness-based methods gain little or nothing on unseen tasks. In the results section: none of the harness methods generalized measurably.",
      "The numbers, share of the feedback budget saved on unseen tasks. Qwen's harness memory: minus 0.01, with an interval that straddles zero. Training the same model's weights by imitation, DAgger: 0.29. Caveat: these are small models, not Opus 5, and the harness did help a bit on tasks it had seen, with expert guidance. But notes and skills didn't transfer.",
    ],
    html: `${css}
      <style>
        .ca .shot{left:140px;top:280px;width:1640px;height:660px;background:var(--bg)}
        .ca .src{top:960px}
        .ca .tiles{position:absolute;left:140px;top:340px;width:1640px;display:grid;grid-template-columns:1fr 1fr;gap:28px}
        .ca .t{border:1.6px solid var(--rule);border-radius:20px;padding:40px 44px;background:var(--bg)}
        .ca .t .k{font:500 20px/1.2 var(--sans);letter-spacing:.08em;text-transform:uppercase;color:var(--faint)}
        .ca .t .v{font:500 150px/1 var(--sans);color:var(--ink);margin:14px 0 8px;font-variant-numeric:tabular-nums;letter-spacing:-.02em}
        .ca .t .d{font:400 28px/1.3 var(--sans);color:var(--muted)}
        .ca .t.w{background:var(--lime);border-color:var(--lime-b)}
        .ca .t.w .v{color:var(--lime-t)}
      </style>
      <div class="kicker">&nbsp;</div>
      <h2>Even when it doesn't cheat, does saved memory help?</h2>
      <div class="shot" data-at="1" data-until="1" data-zoom='{"0":[0.08,0.56,0.84,0.44]}'>
        <div class="cv">
          <img src="screenshots/a5-continual-arc-abstract.webp" alt="Continual-ARC abstract: Harness-based methods gain little or nothing on unseen tasks, whereas weight-based learning shows substantial gains">
          <div class="mark" style="left:60.9%;top:87.6%;width:29.7%;height:3%"></div>
          <div class="mark" style="left:11.2%;top:90.3%;width:33%;height:3%"></div>
        </div>
      </div>
      <a class="src" data-at="1" data-until="1" href="https://arxiv.org/abs/2611.14505" target="_blank">arxiv.org/abs/2611.14505</a>
      <div class="tiles" data-at="2">
        <div class="t"><div class="k">Harness memory · unseen tasks</div><div class="v">−0.01</div><div class="d">share saved · prime-agent, Qwen3.5-9B</div></div>
        <div class="t w"><div class="k">Trained weights · unseen tasks</div><div class="v">0.29</div><div class="d">share saved · DAgger, same model</div></div>
      </div>`,
  });

  // ---- 74: measure it ----
  Deck.add({
    id: "measure-it",
    section: "talk",
    kind: "a5 ms",
    notes: [
      "So the last thing that stays strict: measure it. Don't trust that a saved skill helps, or that the agent didn't cheat. Trace every run and query it.",
      "This is chapter 6: <code>baml query</code> over the spans from one real turn of the workshop agent. (<a href=\"#query\">Guide 6.2</a>.)",
      "Drawn to scale: the model thinks for about 10 seconds; the program it wrote runs in a quarter of a second. Chapter 9 turns queries like this into a dashboard for the agent, so you can see which tools it saved, what code it ran, and whether any of it helped.",
    ],
    html: `${css}
      <style>
        .ms .term{position:absolute;left:140px;top:300px;width:1640px}
        .ms .wf{position:absolute;left:140px;top:740px;width:1640px;display:grid;gap:14px}
        .ms .wf-row{display:grid;grid-template-columns:240px 1fr 120px;gap:20px;align-items:center;font:400 24px/1 var(--mono);color:var(--ink)}
        .ms .wf-row .s{font-family:var(--sans);color:var(--muted);text-align:right}
        .ms .wf-track{position:relative;height:40px;border-left:2px solid var(--rule)}
        .ms .wf-bar{position:absolute;top:3px;bottom:3px;border-radius:8px;border:2px solid var(--lime-b);background:var(--lime)}
        .ms .wf-bar.code{border-color:var(--blue-b);background:var(--blue)}
      </style>
      <div class="kicker">&nbsp;</div>
      <h2>Don't guess. Measure it.</h2>
      <div data-at="1">${Deck.term("step-6", [
        `$ baml query "SELECT span_name, status, duration / 1e6 AS ms FROM spans WHERE span_name IN ('user.NextStep', 'user.run_code') ORDER BY start_time DESC LIMIT 4"`,
        "3 row(s)",
        "span_name      status           ms",
        "user.NextStep  return  4205.873504",
        "user.run_code  return   225.162208",
        "user.NextStep  return  5666.252785",
      ], { size: 24 })}</div>
      <div class="wf" data-at="2">
        ${[["NextStep", 0, 56.2, "5.67 s", ""], ["run_code", 56.2, 2.2, "0.23 s", "code"], ["NextStep", 58.4, 41.6, "4.21 s", ""]].map(([n, l, w, s, c]) =>
          `<div class="wf-row"><span>${n}</span><div class="wf-track"><i class="wf-bar ${c}" style="left:${l}%;width:${w}%"></i></div><span class="s">${s}</span></div>`).join("")}
      </div>`,
  });
})();
