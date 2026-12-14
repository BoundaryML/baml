// Act 5: let's build one. Includes `mix` and `your-own` (moved here from 02-harness.js, where
// "why own the loop?" is earned after Act 4), then `harness-needs` and `ts-vs-baml`.
(() => {
  Deck.title("act-5", "talk", "Act 5", "Let's build one", [
    "Enough looking at other people's harnesses. Before we build our own: you don't have to build every piece from scratch — let's look at how the pieces fit together, and why owning the loop matters.",
  ]);

  // ---- Fitting the pieces together (moved from 02-harness.js) ----
  const hxCss = `
    <style>
      .hx .kicker{position:absolute;left:140px;top:110px}
      .hx h2{position:absolute;left:140px;top:150px;font-size:76px}
      .hx .node{width:400px;text-align:center}
      .hx .node b{font-size:34px}
      .hx .node small{font-size:20px}
      .hx .m{left:770px;top:560px}
      .hx .m b{font-size:40px}
      .hx .proc{left:180px;top:330px;width:1560px;height:660px}
    </style>`;
  const parts = [
    ["loop", "the loop", "ask → act → repeat", 770, 380, "M960 560 L960 500"],
    ["context", "context", "history, prompt", 260, 470, "M770 610 C 710 610 710 530 660 530"],
    ["tools", "tools", "http_request, run_code", 1260, 470, "M1170 610 C 1210 610 1210 530 1260 530"],
    ["memory", "memory", "MEMORY.md, saved chats", 260, 790, "M770 650 C 710 650 710 850 660 850"],
    ["guard", "guardrails", "approvals, secrets, timeouts", 1260, 790, "M1170 650 C 1210 650 1210 850 1260 850"],
  ];
  const mixes = [
    ["Claude Code, as is", "Claude Code", {
      loop: ["t", "Claude Code's loop"], context: ["t", "its system prompt"], tools: ["t", "bash, read, edit, web"],
      memory: ["t", "its sessions"], guard: ["t", "its permission prompts"], model: ["t", "Claude"] }],
    ["Claude Code + your tools", "Claude Code + plugins", {
      loop: ["t", "Claude Code's loop"], context: ["m", "+ your CLAUDE.md"], tools: ["m", "+ your MCP servers, skills"],
      memory: ["m", "CLAUDE.md, skills"], guard: ["m", "+ your hooks"], model: ["t", "Claude"] }],
    ["An agent SDK runs your tools", "an agent SDK", {
      loop: ["t", "the SDK's loop"], context: ["m", "your prompt"], tools: ["m", "your functions"],
      memory: ["m", "your store"], guard: ["m", "your callbacks"], model: ["t", "their API"] }],
    ["Your own loop", "your program", {
      loop: ["m", "a while loop"], context: ["m", "your prompt, history"], tools: ["m", "http_request, run_code"],
      memory: ["m", "MEMORY.md, saved chats"], guard: ["m", "approvals, secrets, timeouts"], model: ["t", "any model API"] }],
    ["Your loop, Claude Code as one tool", "your program", {
      loop: ["m", "a while loop"], context: ["m", "your prompt, history"], tools: ["m", "+ claude -p as a tool"],
      memory: ["m", "MEMORY.md, saved chats"], guard: ["m", "approvals, secrets, timeouts"], model: ["t", "any model API"] }],
  ];
  const lastMix = mixes.length - 1;
  const variants = (fn) => mixes.map((mx, i) =>
    `<span data-at="${i}" data-anim="fade" ${i < lastMix ? `data-until="${i}"` : ""}>${fn(mx, i)}</span>`).join("");
  const ownerOn = (key) => mixes.map(([, , p], i) => `${i}-${i}:${p[key][0] === "m" ? "mine" : "theirs"}`).join(" ");

  Deck.add({
    id: "mix",
    section: "talk",
    kind: "hx mix",
    notes: [
      "You don't have to pick all-or-nothing. Start with Claude Code as is. Everything is theirs: the loop, the prompt, the tools, the permission prompts. You bring nothing but the task.",
      "Most people's first step: keep Claude Code, add your own pieces. MCP servers and skills for tools, CLAUDE.md for context and memory, hooks for guardrails. The loop is still theirs.",
      "An agent SDK, like the Claude Agent SDK or OpenAI's: they run the loop, you hand it your functions, your prompt, your callbacks.",
      "Your own loop. Everything but the model is yours. This is what we build today, and it's why approvals, secrets and traces can live in your code.",
      "And they compose. Your loop can call Claude Code as one more tool, <code>claude -p</code>, when a step needs a coding agent. Or Claude Code can call your agent over MCP. Pieces, not a choice.",
    ],
    html: `${hxCss}
      <style>
        .mix h2{display:grid}
        .mix h2>span{grid-area:1/1}
        .mix .node small{display:grid}
        .mix .node small>span{grid-area:1/1}
        .mix .proc .lbl{display:grid}
        .mix .proc .lbl>span{grid-area:1/1}
        .mix .node.theirs{background:var(--raised);border-color:var(--node)}
        .mix .node.theirs b{color:var(--muted)}
        .mix .node.mine{background:var(--lime);border-color:var(--lime-b)}
        .mix .node.mine b{color:var(--lime-t)}
        .mix .node.mine small{color:var(--lime-t)}
        .mix .legend{position:absolute;right:140px;top:200px;display:flex;gap:14px}
        .mix .legend .chip.mine{background:var(--lime);border-color:var(--lime-b);color:var(--lime-t)}
      </style>
      <div class="kicker">Fitting the pieces together</div>
      <h2>${variants(([t]) => t)}</h2>
      <div class="legend"><span class="chip">theirs</span><span class="chip mine">yours</span></div>
      <div class="proc"><span class="lbl">${variants(([, l]) => l)}</span></div>
      <svg class="edges" viewBox="0 0 1920 1080">${parts.map((p) => `<path d="${p[5]}"/>`).join("")}</svg>
      <div class="node m" data-on="${ownerOn("model")}"><b>model</b><small>${variants(([, , p]) => p.model[1])}</small></div>
      ${parts.map(([k, t, , x, y]) =>
        `<div class="node" style="left:${x}px;top:${y}px" data-on="${ownerOn(k)}"><b>${t}</b><small>${variants(([, , p]) => p[k][1])}</small></div>`).join("")}`,
  });

  Deck.add({
    id: "your-own",
    section: "talk",
    kind: "own",
    notes: [
      "Your tools. Your product's APIs and data, not a generic shell.",
      "Your rules. Who approves what, where secrets live, which user is which. That's product policy, and it belongs in your code.",
      "Your traces. When something goes wrong, you can see every model call and every program it ran.",
      "Your model. Swap providers, or run an open model, without rewriting the product.",
    ],
    html: `
      <style>
        .own .grid{position:absolute;left:140px;right:140px;top:200px;bottom:150px;display:grid;grid-template-columns:repeat(4,1fr);gap:28px}
        .own .col{display:flex;flex-direction:column;gap:44px}
        .own h3{font-size:64px;line-height:1.05}
        .own .fig{flex:1;background:var(--panel);border-radius:20px;padding:34px;display:flex;flex-direction:column;justify-content:center;gap:18px;position:relative}
        .own .mini{border:2.4px solid var(--node);border-radius:14px;background:var(--bg);padding:16px 20px;font:500 24px/1.2 var(--mono);color:var(--ink);box-shadow:var(--shadow)}
        .own .pause{display:inline-block;width:16px;height:20px;margin-right:12px;border-left:5px solid currentColor;border-right:5px solid currentColor;vertical-align:-2px}
        .own .mini.wait{background:var(--yellow);border-color:var(--yellow-b);color:var(--yellow-t);font-family:var(--sans)}
        .own .bar{height:26px;border-radius:7px;background:var(--node)}
        .own .bar.p{background:var(--accent)}
        .own .chips{display:flex;flex-direction:column;gap:14px;align-items:flex-start}
        .own .chip{font-size:26px}
        .own .chip.on{border-color:var(--accent);color:var(--accent);background:var(--accent-soft)}
      </style>
      <div class="grid">
        <div class="col"><h3>Your tools.</h3>
          <div class="fig"><div class="mini">mail.send</div><div class="mini">crm.update_plan</div><div class="mini">tools.hn_top_stories</div></div></div>
        <div class="col" data-at="1"><h3>Your rules.</h3>
          <div class="fig"><div class="mini wait"><span class="pause"></span>ask me first</div><div class="mini">secrets stay on disk</div></div></div>
        <div class="col" data-at="2"><h3>Your traces.</h3>
          <div class="fig">
            <div class="bar p" style="width:92%"></div><div class="bar" style="width:30%;margin-left:8%"></div>
            <div class="bar" style="width:22%;margin-left:40%"></div><div class="bar p" style="width:44%;margin-left:48%"></div>
            <div class="bar" style="width:12%;margin-left:86%"></div></div></div>
        <div class="col" data-at="3"><h3>Your model.</h3>
          <div class="fig"><div class="chips"><span class="chip on">Claude</span><span class="chip">GPT</span><span class="chip">an open model</span></div></div></div>
      </div>`,
  });

  // ---- 75: five things a harness needs ----
  const needs = [
    ["compile", "reflect.Package.compile", "ch. 2, 5", ""],
    ["reflect", "reflect.signature", "ch. 7, 8", ""],
    ["cancel", "with_timeout, cancel()", "ch. 5", ""],
    ["trace", "$trace, baml query", "ch. 6, 9", ""],
    ["sandbox", "Sandbox.new", "proposed", "wait"],
  ];
  Deck.add({
    id: "harness-needs",
    section: "talk",
    kind: "a6 hn",
    notes: [
      "Everything in the last two acts comes down to five things a harness needs from the language it's written in.",
      "Compile: turn the model's string into a program, while yours is running, and get type errors back as text the model can read. Chapters 2 and 5.",
      "Reflect: a function describes itself, its name, arguments, return type and docs. That's <code>describe</code> for free, and how saved tools get found. Chapters 7 and 8.",
      "Cancel: stop the model's program when it runs too long, and everything it spawned. <code>with_timeout</code> and <code>future.cancel()</code>. Chapter 5's watchdog. Remember a busy loop with no await or I/O never hits a checkpoint.",
      "Trace: every model call and every program it ran, as spans you can query. Chapters 6 and 9.",
      "Sandbox: limit what the code can reach. In BAML today you choose what to mount; denying the rest of the stdlib is proposed in BEP 63, not shipped. So in the workshop, run it on your laptop with data you can lose.",
    ],
    html: `
      <style>
        .hn .kicker{position:absolute;left:140px;top:110px}
        .hn h2{position:absolute;left:140px;top:150px;font-size:76px}
        .hn .row{position:absolute;left:140px;top:420px;width:1640px;display:grid;grid-template-columns:repeat(5,1fr);gap:24px}
        .hn .node{position:relative;padding:30px 26px 28px;min-height:250px;display:flex;flex-direction:column}
        .hn .node b{font:500 44px/1.1 var(--serif);color:var(--ink)}
        .hn .node small{margin-top:16px;font-size:20px;line-height:1.35}
        .hn .node .chip{margin-top:auto;align-self:flex-start;font-size:20px}
        .hn .node.wait .chip{background:var(--bg);border-color:var(--yellow-b);color:var(--yellow-t)}
      </style>
      <div class="kicker">&nbsp;</div>
      <h2>What a harness needs from a language</h2>
      <div class="row">
        ${needs.map(([t, api, ch, cls], i) =>
          `<div class="node ${cls}" data-at="${i + 1}"><b>${t}</b><small>${api}</small><span class="chip">${ch}</span></div>`).join("")}
      </div>`,
  });

  // ---- 76: the old deck's TypeScript vs BAML side by side, three tabs ----
  const tabs = [
    ["Describe a tool", "a6-describe-ts", "a6-describe-baml", "baml · reflection"],
    ["Compile and run", "a6-run-ts", "a6-run-baml", "baml · from the workshop's run_code (trimmed)"],
    ["Sandbox it", "a6-sandbox-ts", "a6-sandbox-baml", "baml · proposed in BEP 63, not shipped"],
  ];
  const last = tabs.length - 1;
  const at = (i) => `data-at="${i}" ${i < last ? `data-until="${i}"` : ""}`;
  Deck.add({
    id: "ts-vs-baml",
    section: "talk",
    kind: "a6 vs",
    notes: [
      "The same building blocks, side by side: what you'd write in TypeScript, and what it is in BAML. First, describe a tool to the model. In TypeScript the schema lives in zod and you print it into a declaration, registering every named type by hand. In BAML the function describes itself: <code>reflect.signature</code> gives the docstring, the arguments and the return type, and <code>reflect.Type.of</code> prints the class. (I ran these on BAML 0.27.)",
      "Compile and run. TypeScript: type-check the string against a <code>.d.ts</code> with the compiler API, transpile, then run it in an isolate where every tool is an RPC bridge. BAML: <code>reflect.Package.compile</code> against your own program, a typed <code>CompilationError</code> if it doesn't compile, a typed function out, and <code>with_timeout</code> for the deadline. This is the workshop's <code>run_code</code>, trimmed.",
      "Sandbox it. TypeScript: an empty isolate, and you inject every API by hand, including a fetch with an allowlist. Each Reference is a door back, and limits cover memory and wall time only. BAML, proposed in BEP 63 and not shipped: a sandbox is a package plus a policy. Deny whole stdlib modules, override one function like <code>fetch</code>. Be clear on stage that this tab is a proposal.",
    ],
    html: `
      <style>
        .vs .kicker{position:absolute;left:140px;top:96px}
        .vs h2{position:absolute;left:140px;top:132px;font-size:60px}
        .vs .tabs{position:absolute;left:140px;top:232px;display:flex;gap:14px}
        .vs .tab{display:flex;align-items:center;gap:12px;font:500 24px/1 var(--sans);padding:12px 22px 12px 12px;border-radius:999px;
          border:1.6px solid var(--rule);background:var(--raised);color:var(--muted);transition:all .3s var(--ease)}
        .vs .tab i{font:500 18px/1 var(--mono);font-style:normal;width:32px;height:32px;border-radius:999px;display:grid;place-items:center;background:var(--bg);border:1.6px solid var(--rule)}
        .vs .tab.cur{border-color:var(--accent);background:var(--accent-soft);color:var(--accent)}
        .vs .tab.cur i{background:var(--accent);border-color:var(--accent);color:#fff}
        .vs .tab.done{background:var(--lime);border-color:var(--lime-b);color:var(--lime-t)}
        .vs .tab.done i{border-color:var(--lime-b);color:var(--lime-t)}
        .vs .col{position:absolute;top:320px;width:800px;display:grid}
        .vs .col>div{grid-area:1/1}
        .vs .col.l{left:140px}
        .vs .col.r{left:980px}
        .vs .col .lbl{display:block;margin:0 0 12px 4px;font-size:17px}
        .vs .col .lbl.prop{color:var(--yellow-t)}
        .vs .code{width:800px}
      </style>
      <div class="kicker">&nbsp;</div>
      <h2>Same pieces: TypeScript vs BAML</h2>
      <div class="tabs">
        ${tabs.map(([t], i) => `<span class="tab" data-on="${i}-${i}:cur${i < last ? ` ${i + 1}:done` : ""}"><i>${i + 1}</i>${t}</span>`).join("")}
      </div>
      <div class="col l">
        ${tabs.map(([, ts], i) => `<div ${at(i)}><span class="lbl">typescript · what you'd write</span>${Deck.code(ts, { size: 18 })}</div>`).join("")}
      </div>
      <div class="col r">
        ${tabs.map(([, , bm, lbl], i) => `<div ${at(i)}><span class="lbl ${i === last ? "prop" : ""}">${lbl}</span>${Deck.code(bm, { size: 18 })}</div>`).join("")}
      </div>`,
  });
})();
