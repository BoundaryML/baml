// Cold open follow-up: one slide defining what a harness is, before Act 1 starts.
// (The "mix" and "your-own" slides moved to 07-lets-build-one.js, where "why own the loop?" lands.)
(() => {
  const css = `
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

  const model = (sub = "Claude, GPT, open models") =>
    `<div class="node m"><b>model</b><small>${sub}</small></div>`;

  // the harness parts: [key, title, sub, left, top, edge from the model]
  const parts = [
    ["loop", "the loop", "ask → act → repeat", 770, 380, "M960 560 L960 500"],
    ["context", "context", "history, prompt", 260, 470, "M770 610 C 710 610 710 530 660 530"],
    ["tools", "tools", "http_request, run_code", 1260, 470, "M1170 610 C 1210 610 1210 530 1260 530"],
    ["memory", "memory", "MEMORY.md, saved chats", 260, 790, "M770 650 C 710 650 710 850 660 850"],
    ["guard", "guardrails", "approvals, secrets, timeouts", 1260, 790, "M1170 650 C 1210 650 1210 850 1260 850"],
  ];

  Deck.add({
    id: "harness-around",
    section: "talk",
    kind: "hx",
    notes: [
      "A model on its own is just a function: text in, text out. The harness is everything around the model. It's the program you write.",
      "The loop: ask the model what to do, do it, add the result, ask again. An agent is just a while loop. Chapter 3.",
      "Context: what you send each time. The history, the prompt, the tool docs.",
      "Tools: what it can actually do. We start with one, <code>http_request</code>, and add <code>run_code</code> in chapter 5.",
      "Memory: what survives the chat. Saved chats in chapter 10, MEMORY.md in chapter 14.",
      "Guardrails: what it may not do without you. Approvals, secrets, timeouts. Chapters 12 and 13.",
    ],
    html: `${css}
      <div class="kicker">&nbsp;</div><h2>The harness is everything around the model</h2>
      <div class="proc"><span class="lbl">harness</span></div>
      <svg class="edges" viewBox="0 0 1920 1080">
        ${parts.map(([k, , , , , d], i) => `<path d="${d}" data-at="${i + 1}"/>`).join("")}
      </svg>
      ${model()}
      ${parts.map(([k, t, sub, x, y], i) =>
        `<div class="node" style="left:${x}px;top:${y}px" data-at="${i + 1}" data-on="${i + 1}-${i + 1}:new"><b>${t}</b><small>${sub}</small></div>`).join("")}`,
  });
})();
