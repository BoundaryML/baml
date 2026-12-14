// What we'll build: right after the primer. Ladder scope + full architecture with strict guardrails
// (moved here from 07b-today.js), the guide's opening replay, and one message flowing through it.
(() => {
  Deck.title("build", "primer", "Part B", "What we'll build", [
    "Before we set up, let's see where we end up, and how the pieces connect.",
  ]);

  // ---- Today: rungs 1 to 3 + strict guardrails (moved from 07b-today.js to avoid double-intro)
  const strict = { approvals: "wait", secrets: "wait", cloud: "wait", users: "wait" };

  Deck.add({
    id: "today-ladder",
    section: "primer",
    kind: "head today-l",
    notes: [
      "This afternoon we build an agent. On the ladder, that's rungs 1 to 3: first it picks one tool per turn, then it writes whole programs, then it keeps and edits its own code. We don't go to rung 4.",
    ],
    html: `
      <style>.today-l .ladder{position:absolute}</style>
      <div class="kicker">What we'll build</div>
      <h2>What we'll build: rungs 1 to 3</h2>
      ${Deck.ladder({ done: [1, 2, 3], style: "left:140px;top:300px;width:1100px",
        attrs: { 0: 'data-on="0:dim"', 4: 'data-on="0:dim"' } })}`,
  });

  Deck.add({
    id: "today",
    section: "primer",
    kind: "head today",
    notes: [
      "And this is the program: one BAML program, fifteen steps, one git tag each. The number on each box is the chapter where we build it.",
      "While the model gets more freedom, these parts stay strict. Approvals, secrets, traces and user tags are ours. The model can't edit them, and they don't depend on it behaving. That's the \"what\" from Act 4.",
    ],
    html: `
      <div class="kicker">What we'll build</div>
      <h2>The guardrails stay strict</h2>
      ${Deck.arch({ upto: 15, tags: "chapter", states: { 1: { mark: strict } } })}`,
  });

  // the guide's opening replay ("Where we end up", page/workshop.src.html #hero), from a real run
  const MSGS = [
    { cls: "user", html: "Save a tool that gets the top Hacker News stories, then show me the top 3." },
    { cls: "card", html: `<b>create_tool</b>hn_top_stories <span class="bad">&times; add a /// doc comment above function hn_top_stories</span>` },
    { cls: "card", html: `<b>create_tool</b>hn_top_stories <span class="ok">saved hn_top_stories(limit: int) -&gt; HnStory[]</span>` },
    { cls: "card", html: `<b>run_code</b>function run() -&gt; tools.HnStory[] { tools.hn_top_stories(3) }` },
    { cls: "reply", html: `Top 3 on Hacker News right now:<ol><li>Thank You HN: Six Years of Mathematics (752 points)</li>
      <li>Critical Vulnerability Chain in TeamViewer Clients (530 points)</li><li>No Internet, No Problem: LoRa for an Off-Grid Alpine Hut (522 points)</li></ol>` },
  ];

  // chat pieces, shared by W1 (large) and W3 (narrow)
  const chatCss = `
    .wchat{display:flex;flex-direction:column;gap:18px}
    .wchat .m{max-width:94%;transition:opacity .45s var(--ease),transform .45s var(--ease)}
    .wchat .m.user{align-self:flex-end;background:var(--blue);color:var(--blue-t);padding:14px 22px;border-radius:24px 24px 6px 24px}
    .wchat .m.card{border:2px solid var(--rule);border-radius:12px;padding:12px 16px;font-family:var(--mono);color:var(--body);background:var(--raised);overflow-wrap:anywhere}
    .wchat .m.card b{display:block;font:500 .8em/1 var(--sans);color:var(--muted);margin-bottom:8px;letter-spacing:.02em}
    .wchat .m.card .ok{color:var(--ok)}
    .wchat .m.card .bad{color:var(--bad)}
    .wchat .m.reply{color:var(--ink)}
    .wchat .m.reply ol{margin:6px 0 0;padding-left:1.3em}
    .wchat .m.past{opacity:.38}`;
  const chat = (stepOf, pastOf = () => null) => MSGS.map((m, i) => {
    const past = pastOf(i);
    return `<div class="m ${m.cls}" data-at="${stepOf(i)}" ${past !== null ? `data-on="${past}:past"` : ""}>${m.html}</div>`;
  }).join("");

  // ---- W1: the chat and the tools list
  Deck.add({
    id: "build-chat",
    section: "primer",
    kind: "head wb1",
    notes: [
      "This is where we end up by the end of the afternoon. A chat UI, and on the right, the tools the agent has. It starts with exactly one built-in tool, <code>http_request</code>. This is replayed from a real run. (Guide: <a href=\"#overview\">#overview</a>, \"Where we end up\".)",
      "I ask it to save a tool that gets the top Hacker News stories, then show me the top 3.",
      "It writes the tool and tries to save it. The save fails a check: every saved tool needs a <code>///</code> doc comment, because that comment is what the model reads next time.",
      "So it fixes its own code and saves again. Now <code>hn_top_stories</code> shows up in the tools list. The agent wrote that tool. Nobody gave it to it.",
      "And it uses it straight away: <code>run_code</code> runs a tiny program that calls the tool it just saved.",
      "Then it answers. Next time anyone asks for Hacker News stories, it doesn't rewrite this code: the tool is already there.",
    ],
    html: `
      <style>
        ${chatCss}
        .wb1 .wbox{position:absolute;left:140px;right:140px;top:284px;bottom:84px;display:grid;grid-template-columns:minmax(0,1.75fr) minmax(0,1fr);gap:22px;padding:22px}
        .wb1 .wchat{background:var(--bg);border:2px solid var(--rule);border-radius:16px;padding:24px 28px;font:400 25px/1.4 var(--sans);box-shadow:var(--shadow)}
        .wb1 .wchat{gap:14px}
        .wb1 .wchat .m.card{font-size:20px;line-height:1.45}
        .wb1 .wtools{padding:6px 6px}
        .wb1 .wtools .lbl{display:block;margin:6px 0 18px}
        .wb1 .tool{position:relative;border:2px solid var(--node);border-radius:14px;background:var(--bg);box-shadow:var(--shadow);padding:16px 20px;margin-bottom:16px;font-size:21px;line-height:1.4;
          transition:opacity .45s var(--ease),transform .45s var(--ease)}
        .wb1 .tool b{display:block;font:500 22px/1.3 var(--mono);color:var(--ink);margin-bottom:6px}
        .wb1 .tool small{font-size:20px;color:var(--muted)}
        .wb1 .tool .o{position:absolute;right:14px;top:14px;font:500 16px/26px var(--sans);color:var(--muted);background:var(--raised);border-radius:999px;padding:0 12px}
        .wb1 .tool.new{border-color:var(--lime-b);background:var(--lime)}
        .wb1 .tool.new b,.wb1 .tool.new small{color:var(--lime-t)}
        .wb1 .tool.new .o{background:var(--bg);color:var(--lime-t)}
      </style>
      <div class="kicker">What we'll build</div>
      <h2>Where we end up</h2>
      <div class="wbox panel">
        <div class="wchat">${chat((i) => i + 1)}</div>
        <div class="wtools">
          <span class="lbl">Tools</span>
          <div class="tool"><span class="o">built-in</span><b>http_request(url, ...)</b><small>Sends an HTTP request and returns the status code and body.</small></div>
          <div class="tool new" data-at="3"><span class="o">agent</span><b>hn_top_stories(limit: int)</b><small>Returns the current top Hacker News stories.</small></div>
        </div>
      </div>`,
  });

  // ---- W3: the W1 chat replayed beside the architecture; each message lights the boxes it passes through
  // [message index or null, turns started on that step]
  // each path's caption quotes the real chat (MSGS), since the chat itself no longer fits beside the figure
  const BEATS = [
    [0, [{ path: "your message: browser server loop | Save a tool that gets the top Hacker News stories" }]],
    [1, [{ path: "create_tool: loop model sandbox toolbox! | × add a /// doc comment" }]],
    [2, [{ path: "create_tool again: toolbox+ reflection+ | saved hn_top_stories(limit: int)" }]],
    [3, [{ path: "run_code: loop sandbox apis | tools.hn_top_stories(3)" }]],
    [4, [{ path: "the reply: loop server browser | Top 3 on Hacker News right now: …" }, { path: "loop cloud", delay: 1500, chips: false }]],
  ];
  const turns = BEATS.flatMap(([, ts], i) => ts.map((t) => ({ ...t, at: i + 1, ms: 560 })));
  Deck.add({
    id: "build-turn",
    section: "primer",
    kind: "head wb3",
    notes: [
      "Now let's send that same chat through the system and watch which parts each message touches.",
      "My message goes from the browser to the server, and the server hands it to the agent loop.",
      "The loop asks the model what to do. The model writes a tool, the sandbox compiles it, and the toolbox checks it before saving. The check fails: no doc comment. The error goes back to the model as a result.",
      "The fixed tool passes. The toolbox saves it, and reflection reads its signature, so the UI lists it and the next prompt describes it.",
      "<code>run_code</code>: the loop sends the model's program to the sandbox, and the program calls the new tool, which calls the Hacker News API.",
      "The reply goes back through the server to the browser. And every step of it, every model call and every program, was sent as spans to Boundary Cloud, so we can see what it did. That's the whole system. Next, setup.",
    ],
    html: `
      <div class="kicker">What we'll build</div>
      <h2>Watch one message go through it</h2>
      ${Deck.arch({ turns })}`,
  });
})();
