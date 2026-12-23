// Act 2: from tool calls to code. The old codemode deck's diagrams (RoundTrips, TokenBars, Codemode,
// ContextBloat, the programmatic tool calling hops), redrawn in the guide's style, then one context
// window panel reused across slides 15 to 15e.
//
// Token counts are estimates (about 4 characters a token) for the old deck's p0-bugs run and the
// guide's chapter 8 run. They're worked out once here so every slide agrees:
//   tool calling      6 model calls, 9,490 in the window at the end, 43,130 sent in all
//   code mode         2 calls, 1,840 in the window, 3,320 sent (API docs not counted yet)
//   + docs in prompt  2 calls, 279,140 in the window, 557,920 sent
//   + search/describe 3 calls, 7,360 sent (a 900-token lookup instead of 278,800 of docs)
(() => {
  const fmt = (n) => n.toLocaleString("en-US");

  const css = `
    <style>
      .a2 .kicker{position:absolute;left:140px;top:110px}
      .a2 h2.t{position:absolute;left:140px;top:150px;font-size:68px;line-height:1.1;max-width:1640px}

      /* a packet that travels from (--x0,--y0) to (--x1,--y1), and back for a round trip */
      .a2 .pk{position:absolute;width:22px;height:22px;margin:-11px 0 0 -11px;border-radius:50%;background:var(--accent);
        box-shadow:0 0 0 6px var(--accent-soft);opacity:0;left:var(--x0);top:var(--y0)}
      .a2 .pk.res{width:30px;height:30px;margin:-15px 0 0 -15px;background:var(--node);box-shadow:0 0 0 6px var(--raised)}
      .a2 .pk.go{animation:a2-trip 1.1s var(--ease) var(--d,0s) forwards}
      .a2 .pk.hop.go{animation-name:a2-hop;animation-duration:.8s}
      @keyframes a2-trip{0%{opacity:0;left:var(--x0);top:var(--y0)}10%{opacity:1}45%{opacity:1;left:var(--x1);top:var(--y1)}
        55%{left:var(--x1);top:var(--y1)}90%{opacity:1}100%{opacity:0;left:var(--x0);top:var(--y0)}}
      @keyframes a2-hop{0%{opacity:0;left:var(--x0);top:var(--y0)}15%{opacity:1}85%{opacity:1;left:var(--x1);top:var(--y1)}
        100%{opacity:0;left:var(--x1);top:var(--y1)}}

      /* role colours, shared by the strips, the bars and the context window */
      .a2 .sw{display:inline-block;width:30px;height:20px;border-radius:5px;border:1.6px solid var(--node);background:var(--bg);vertical-align:-3px}
      .a2 .sw.sys{background:transparent;border-style:dashed;border-color:var(--edge)}
      .a2 .sw.user{background:var(--blue);border-color:var(--blue-b)}
      .a2 .sw.res{background:var(--rule);border-color:var(--node)}
      .a2 .sw.look{background:var(--yellow);border-color:var(--yellow-b)}
      .a2 .sw.reply{background:var(--lime);border-color:var(--lime-b)}
    </style>`;

  Deck.title("act-2", "talk", "Act 2", "From tool calls to code", [
    "You can't write a workflow for every input. So we climb onto the ladder: Rung 1 is tool calling, where the model picks one tool per turn; Rung 2 is code mode, where it writes the whole program.",
  ]);

  Deck.add({
    id: "rung-1",
    section: "talk",
    kind: "a2",
    notes: [
      "First step off static workflows: Rung 1. Instead of hardcoding the sequence of steps, you hand the model a list of tools and let it pick one per turn.",
    ],
    html: `${css}
      <div class="kicker">&nbsp;</div>
      <h2 class="t">Rung 1: the model picks one tool per turn</h2>
      ${Deck.ladder({ cur: 1, style: "left:140px;top:300px;width:1100px" })}`,
  });

  Deck.add({
    id: "a2-hands",
    section: "talk",
    kind: "statement",
    notes: [
      "Quick show of hands. Who has heard of code mode? Who uses it?",
      "And who has used <code>eval()</code>? Keep that hand in mind. We come back to <code>eval</code> in Act 4.",
    ],
    html: `
      <div class="kicker">Show of hands</div>
      <h2>Who uses code mode?</h2>
      <h2 data-at="1" style="margin-top:24px">Who uses <code style="font-size:.86em">eval()</code>?</h2>`,
  });

  // ---- RoundTrips: every tool result goes back through the model ----
  const rtTools = [
    ["github", "search_issues", 300],
    ["linear", "create_issue", 500],
    ["slack", "post", 700],
  ];
  const rtY = (top) => top + 56; // node centre
  Deck.add({
    id: "a2-round-trips",
    section: "talk",
    kind: "a2 rt",
    notes: [
      "Plain tool calling. The model on the left, three tools on the right. The task: find the p0 bugs on GitHub, file a Linear ticket for each, and post to Slack.",
      "The model asks for a GitHub search. The harness runs it, and the whole result goes back to the model: every issue body, every comment.",
      "Only then can the model ask for the next call, a Linear ticket, using what came back. Another full round trip.",
      "Then Slack. Each tool result is a trip through the model, and each one lands in the context window, at the bottom.",
      "Finally the reply. Four model calls for three tools. Call A, then B with A's output, then C with B's: the model is the glue, and it's slow, expensive glue. MCP makes it worse: the whole tool catalog sits in the prompt too.",
    ],
    html: `${css}
      <style>
        .rt .node{width:440px}
        .rt .node b{font-size:30px}
        .rt .mdl{left:260px;top:500px;width:340px;text-align:center}
        .rt .ctx{position:absolute;left:140px;top:856px;width:1640px;height:136px;background:var(--panel);border-radius:16px;padding:22px 26px}
        .rt .ctx .row{display:flex;gap:8px;align-items:center;margin-top:16px;height:46px}
        .rt .cx{height:46px;border-radius:7px;border:1.6px solid var(--node);background:var(--bg);font:400 22px/43px var(--mono);color:var(--muted);padding:0 10px;white-space:nowrap}
        .rt .cx.user{background:var(--blue);border-color:var(--blue-b);color:var(--blue-t);font-family:var(--sans)}
        .rt .cx.call{color:var(--ink)}
        .rt .cx.res{background:var(--rule);border-color:var(--node)}
        .rt .cx.reply{background:var(--lime);border-color:var(--lime-b);color:var(--lime-t);font-family:var(--sans)}
      </style>
      <div class="kicker">Tool calling</div>
      <h2 class="t">Every tool result is a round trip</h2>
      <svg class="edges" viewBox="0 0 1920 1080">
        ${rtTools.map(([, , top]) => `<path d="M600 556 C 900 556 900 ${rtY(top)} 1200 ${rtY(top)}"/>`).join("")}
      </svg>
      <div class="node mdl"><b>model</b><small>picks the next tool</small></div>
      ${rtTools.map(([svc, fn, top]) => `<div class="node" style="left:1200px;top:${top}px"><b>${svc}</b><small>${svc}.${fn}</small></div>`).join("")}
      ${rtTools.map(([, , top], i) =>
        `<div class="pk" style="--x0:612px;--y0:556px;--x1:1188px;--y1:${rtY(top)}px" data-on="${i + 1}:go"></div>`).join("")}
      <div class="ctx"><span class="lbl">context window</span>
        <div class="row">
          <span class="cx user">you</span>
          <span class="cx call" data-at="1">search_issues</span><span class="cx res" data-at="1" style="width:470px;transition-delay:.5s">issue bodies, comments</span>
          <span class="cx call" data-at="2">create_issue</span><span class="cx res" data-at="2" style="width:170px;transition-delay:.5s">ticket</span>
          <span class="cx call" data-at="3">post</span><span class="cx res" data-at="3" style="width:130px;transition-delay:.5s">message</span>
          <span class="cx reply" data-at="4">reply</span>
        </div>
      </div>`,
  });

  // ---- The context window: one panel, reused across 15 to 15e ----
  const ROLE = { sys: "system", user: "user", call: "tool call", res: "result", look: "lookup", lres: "result", reply: "reply" };
  // a message row: role, text (a string, or an array of lines), tokens, extra attributes
  const M = (role, text, n, attrs = "") => {
    const x = Array.isArray(text) ? `<span class="x ml">${text.map((l) => `<span>${l}</span>`).join("")}</span>` : `<span class="x">${text}</span>`;
    return `<div class="m ${role}" ${attrs}><span class="r">${ROLE[role]}</span>${x}<span class="n">${n === "" ? "" : fmt(n)}</span></div>`;
  };
  // counter states, one per step: [tokens in the window, model calls, tokens sent]
  const counter = (states) => (el, k) => {
    const [n, calls, sent] = states[Math.min(k, states.length - 1)];
    el.querySelector(".cw-n").textContent = fmt(n);
    el.querySelector(".cw-s").textContent = `${calls} model call${calls === 1 ? "" : "s"} · ${fmt(sent)} sent`;
  };
  const win = (rows, [n, calls, sent]) => `
    <div class="win">
      <div class="win-h"><span class="lbl">context window</span>
        <div class="cnt"><b class="cw-n">${fmt(n)}</b><span>tokens</span>
          <small class="cw-s">${calls} model calls · ${fmt(sent)} sent</small></div></div>
      <div class="msgs">${rows}</div>
    </div>`;
  const legend = `
    <div class="leg">
      <span><i class="sw sys"></i>system prompt</span><span><i class="sw user"></i>user</span>
      <span><i class="sw"></i>tool call</span><span><i class="sw res"></i>tool result</span>
      <span><i class="sw look"></i>lookup</span><span><i class="sw reply"></i>reply</span>
    </div>`;

  const cwCss = `${css}
    <style>
      .cw h2.t{font-size:62px;width:600px;line-height:1.1}
      .cw .win{position:absolute;left:800px;top:90px;width:980px;height:900px;background:var(--panel);border:1.6px solid var(--rule);border-radius:20px;overflow:hidden}
      .cw .win-h{display:flex;align-items:flex-end;justify-content:space-between;padding:26px 30px 22px;border-bottom:1.6px solid var(--rule);background:var(--bg)}
      .cw .cnt{text-align:right}
      .cw .cnt b{font:500 46px/1 var(--sans);color:var(--ink);font-variant-numeric:tabular-nums}
      .cw .cnt>span{font:400 22px var(--sans);color:var(--muted);margin-left:10px}
      .cw .cnt small{display:block;margin-top:10px;font:400 22px/1 var(--mono);color:var(--faint);font-variant-numeric:tabular-nums}
      .cw .msgs{padding:18px 24px;display:flex;flex-direction:column;gap:7px}
      .cw .m{display:flex;align-items:flex-start;gap:14px;border:1.6px solid var(--node);border-radius:10px;background:var(--bg);
        padding:7px 14px;font:400 20px/1.4 var(--mono);color:var(--ink)}
      .cw .m .r{display:none;flex:none;width:86px;font:500 13px/1 var(--sans);letter-spacing:.08em;text-transform:uppercase;color:var(--faint);padding-top:8px}
      .cw .m .x{flex:1;min-width:0;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
      .cw .m .x.ml span{display:block;overflow:hidden;text-overflow:ellipsis;white-space:pre}
      .cw .m .n{flex:none;font:400 18px/1.55 var(--mono);color:var(--faint);font-variant-numeric:tabular-nums}
      .cw .m.user{background:var(--blue);border-color:var(--blue-b);color:var(--blue-t);font-family:var(--sans)}
      .cw .m.res{background:var(--rule);border-color:var(--node);color:var(--muted)}
      .cw .m.look,.cw .m.lres{background:var(--yellow);border-color:var(--yellow-b);color:var(--yellow-t)}
      .cw .m.reply{background:var(--lime);border-color:var(--lime-b);color:var(--lime-t);font-family:var(--sans)}
      .cw .m.sys{background:transparent;border-style:dashed;border-color:var(--edge);color:var(--muted);font-family:var(--sans)}
      .cw .m.sys .lb,.cw .m.sys .n{display:grid;justify-items:end}
      .cw .m.sys .lb{justify-items:start}
      .cw .m.sys .lb>span,.cw .m.sys .n>span{grid-area:1/1}
      .cw .m .more{display:block;max-height:0;overflow:hidden;transition:max-height .9s var(--ease);font:400 20px/1.75 var(--mono);color:var(--muted)}
      .cw .m.big .more{max-height:760px}
      .cw .m .more b{font-weight:500;color:var(--ink)}
      .cw .msgs .m.gone{display:none}
      .cw .leg{position:absolute;left:140px;top:850px;width:580px;display:grid;grid-template-columns:1fr 1fr;gap:16px 24px;font:400 22px/1 var(--sans);color:var(--muted)}
      .cw .leg span{display:flex;align-items:center;gap:12px}
      .cw .out{position:absolute;left:140px;top:420px;width:580px;border:1.6px dashed var(--edge);border-radius:14px;padding:20px 22px 22px}
      .cw .out .lbl{display:block;margin-bottom:14px}
      .cw .out .m{opacity:.6}
      .cw .out .m .r{display:none}
      .cw .out .m+.m{margin-top:8px}
    </style>`;

  const userP0 = M("user", "File a Linear ticket for each p0 bug, then tell #eng.", 20);

  // ---- Problem 1, stated on its own ----
  Deck.add({
    id: "a2-problem-1",
    section: "talk",
    kind: "statement kit-problem",
    notes: [
      "That's the problem with tool calling. The model is the glue: every action it takes, every call and every result in between, has to pass through its context. More steps, more bloat, more model calls.",
    ],
    html: `<div class="kicker">Problem 1</div><h2>Every action the model takes bloats its context</h2>`,
  });

  // ---- TokenBars: every in-between step goes through the model, and the context grows ----
  // segments: [role, tokens, label]
  const SYS = ["sys", 1500, "system prompt"], USER = ["user", 20];
  const turns = [
    [SYS, USER],
    [SYS, USER, ["call", 40], ["res", 5400, "3 issue bodies"]],
    [SYS, USER, ["call", 40], ["res", 5400, "3 issue bodies"], ["call", 120], ["res", 600]],
    [SYS, USER, ["call", 40], ["res", 5400, "3 issue bodies"], ["call", 120], ["res", 600], ["call", 120], ["res", 600]],
    [SYS, USER, ["call", 40], ["res", 5400, "3 issue bodies"], ["call", 120], ["res", 600], ["call", 120], ["res", 600], ["call", 120], ["res", 600]],
    [SYS, USER, ["call", 40], ["res", 5400, "3 issue bodies"], ["call", 120], ["res", 600], ["call", 120], ["res", 600], ["call", 120], ["res", 600], ["call", 80], ["res", 250]],
  ];
  const turnAt = [0, 1, 2, 2, 2, 3];
  const PX = 1180 / 9450;
  Deck.add({
    id: "a2-expensive",
    section: "talk",
    kind: "a2 tb",
    notes: [
      "Here's the same run, as the model sees it. With tool calling, every step in between has to go through the model: it writes the call, the result comes back into its context, and only then can it pick the next step. Step 1 is the system prompt, three tool schemas and your message. About 1,500 tokens.",
      "Step 2: the search. Its call and its whole result land in the context: three full issue bodies with their comments. That one result is most of the window, and the model only needed a few fields from it.",
      "Each Linear ticket is another step: another call, another full API response, all of it in the context. The issue bodies are still sitting there too.",
      "Step 6 posts to Slack. The window ends at about 9,500 tokens, nearly all of it in-between results.",
      "And every step is a model call over everything so far: 43,000 tokens processed to do three tools' work. More steps, more bloat. Connect a few MCP servers and their whole catalog sits in there as well. (Token counts are estimates, about 4 characters a token.)",
    ],
    html: `${css}
      <style>
        .tb .rows{position:absolute;left:140px;top:300px;width:1640px;display:flex;flex-direction:column;gap:20px}
        .tb .row{display:flex;align-items:center;gap:24px}
        .tb .nm{width:110px;flex:none;font:500 22px/1 var(--sans);color:var(--muted)}
        .tb .bar{display:flex;gap:3px;height:58px;width:1200px;flex:none}
        .tb .sg{height:100%;min-width:6px;border-radius:6px;border:1.6px solid var(--node);background:var(--bg);
          font:400 19px/55px var(--mono);color:var(--muted);padding:0 12px;white-space:nowrap;overflow:hidden}
        .tb .sg.sys{background:var(--panel);border-style:dashed;border-color:var(--edge)}
        .tb .sg.user{background:var(--blue);border-color:var(--blue-b)}
        .tb .sg.res{background:var(--rule)}
        .tb .sg.call,.tb .sg.user{padding:0}
        .tb .tot{width:200px;flex:none;text-align:right;font:500 30px/1 var(--sans);color:var(--ink);font-variant-numeric:tabular-nums}
        .tb .sum{position:absolute;left:140px;right:140px;top:850px;display:flex;justify-content:flex-end;align-items:baseline;gap:20px;
          border-top:1.6px solid var(--rule);padding-top:26px}
        .tb .sum .lbl{font-size:20px}
        .tb .sum b{font:500 54px/1 var(--sans);color:var(--ink);font-variant-numeric:tabular-nums}
        .tb .legend{position:absolute;left:140px;top:902px;display:flex;gap:30px;font:400 22px/1 var(--sans);color:var(--muted)}
        .tb .legend span{display:flex;align-items:center;gap:10px}
      </style>
      <div class="kicker">Tool calling</div>
      <h2 class="t">Step by step, the context grows with tool results</h2>
      <div class="rows">
        ${turns.map((segs, i) => {
          const tot = segs.reduce((a, s) => a + s[1], 0);
          return `<div class="row" data-at="${turnAt[i]}" ${turnAt[i] === 2 ? `style="transition-delay:${(i - 2) * 0.25}s"` : ""}>
            <span class="nm">step ${i + 1}</span>
            <div class="bar">${segs.map(([r, n, l]) => `<div class="sg ${r}" style="width:${Math.round(n * PX)}px">${l || ""}</div>`).join("")}</div>
            <span class="tot">${fmt(tot)}</span></div>`;
        }).join("")}
      </div>
      <div class="legend">
        <span><i class="sw sys"></i>system prompt</span><span><i class="sw user"></i>user</span>
        <span><i class="sw"></i>tool call</span><span><i class="sw res"></i>tool result</span>
      </div>
      <div class="sum" data-at="4"><span class="lbl">processed over 6 model calls</span><b>43,130</b><span class="lbl">tokens</span></div>`,
  });

  // ---- Rung 2: code mode ----
  Deck.add({
    id: "rung-2",
    section: "talk",
    kind: "a2",
    notes: [
      "So we climb to Rung 2: instead of picking one tool per turn, the model writes the whole program.",
    ],
    html: `${css}
      <div class="kicker">&nbsp;</div>
      <h2 class="t">Rung 2: the model writes the whole program</h2>
      ${Deck.ladder({ cur: 2, done: [1], style: "left:140px;top:300px;width:1100px" })}`,
  });

  // ---- Codemode: the model writes one script, the sandbox does the round trips ----
  const sbTools = [["github", 1180], ["linear", 1390], ["slack", 1600]];
  Deck.add({
    id: "a2-script",
    section: "talk",
    kind: "a2 cm",
    notes: [
      "Code mode. Instead of picking one tool per turn, the model writes a program that does the whole task. This is the program, in BAML, the language we'll use today. The tools are just functions in scope.",
      "One tool call: <code>run_code</code>, with the program as its argument. It goes to a sandbox, not back to the model.",
      "The sandbox makes the calls: search, three tickets, one Slack post. At machine speed, with no model in between. Loops and <code>map</code> are just code.",
      "One small result goes back to the model: three ticket ids and <code>posted: true</code>. The issue bodies never left the sandbox.",
    ],
    html: `${css}
      <style>
        .cm .node{width:300px;text-align:center}
        .cm .node b{font-size:30px}
        .cm .tl3{width:180px;padding:18px 10px}
        .cm .tl3 b{font-size:26px}
        .cm .rlab{position:absolute;left:1500px;top:440px;font:400 20px/1.3 var(--mono);color:var(--muted)}
      </style>
      <div class="kicker">Fix 1: code mode</div>
      <h2 class="t">Instead, let it write a script</h2>
      ${Deck.code("a2-script", {
        file: "run_code(program)", size: 21, style: "position:absolute;left:140px;top:300px;width:960px",
        lineAttrs: { 7: 'data-on="2-2:hl"', 8: 'data-on="2-2:hl"', 9: 'data-on="2-2:hl"', 10: 'data-on="2-2:hl"', 11: 'data-on="2-2:hl"', 12: 'data-on="3:hl"' },
      })}
      <svg class="edges" viewBox="0 0 1920 1080">
        <line x1="1480" y1="402" x2="1480" y2="560"/>
        ${sbTools.map(([, x]) => `<path d="M1480 668 C 1480 730 ${x + 90} 730 ${x + 90} 790"/>`).join("")}
      </svg>
      <div class="node" style="left:1330px;top:290px"><b>model</b><small>writes the program</small></div>
      <div class="node" style="left:1330px;top:560px" data-on="1-2:hot"><b>sandbox</b><small>run_code</small></div>
      ${sbTools.map(([n, x]) => `<div class="node tl3" style="left:${x}px;top:790px"><b>${n}</b></div>`).join("")}
      <div class="pk hop" style="--x0:1480px;--y0:410px;--x1:1480px;--y1:552px" data-on="1:go"></div>
      ${sbTools.map(([, x], i) =>
        `<div class="pk" style="--x0:1480px;--y0:676px;--x1:${x + 90}px;--y1:782px;--d:${i * 0.12}s;animation-duration:.6s" data-on="2:go"></div>`).join("")}
      <div class="pk hop res" style="--x0:1480px;--y0:552px;--x1:1480px;--y1:410px" data-on="3:go"></div>
      <div class="rlab" data-at="3">{ tickets: [...],<br>&nbsp;&nbsp;posted: true }</div>`,
  });

  Deck.add({
    id: "a2-one-turn",
    section: "talk",
    kind: "statement",
    notes: [
      "Faster: one model turn instead of one per tool. In our p0 run that's two model calls instead of six, and nobody waits on the model between tool calls.",
      "Cheaper: results never enter the context. Filter, fan out, aggregate a 50,000-row payload in code; the model only sees the summary. Anthropic measured it: adding programmatic tool calling on top of basic search tools improved accuracy by 11% on average and used 24% fewer input tokens (BrowseComp and DeepSearchQA; claude.com/blog/improved-web-search-with-dynamic-filtering).",
    ],
    html: `
      <div class="kicker">Why code mode?</div>
      <h2>One turn, not ten.</h2>
      <h2 data-at="1" style="margin-top:18px">Results skip the context.</h2>`,
  });

  // 15b: code mode, the same task
  const scriptLines = ['run_code(program)', '  let bugs = github.search_issues(...)', '  bugs.map((b) -> { linear.create_issue(...) })', '  slack.post("#eng", ...)'];
  const resultP0 = "{ tickets: [ENG-1001, ENG-1002, ENG-1003], posted: true }";
  const replyP0 = "Filed ENG-1001, ENG-1002 and ENG-1003 and posted to #eng.";
  Deck.add({
    id: "a2-cw-code",
    section: "talk",
    kind: "a2 cw",
    notes: [
      "Same task, code mode. The system prompt now offers one tool, <code>run_code</code>. Same request.",
      "One tool call: the program. About 250 tokens.",
      "The sandbox runs it. The issue bodies, the Linear responses and the Slack response all stay out here, in the sandbox. What comes back is one line: three ticket ids and <code>posted: true</code>.",
      "The reply. About 1,800 tokens in the window, two model calls, 3,300 sent, against 43,000 for tool calling.",
    ],
    onStep: counter([[1520, 0, 0], [1770, 1, 1520], [1800, 1, 1520], [1840, 2, 3320]]),
    html: `${cwCss}
      <div class="kicker">The context window</div>
      <h2 class="t">Code mode: one call, one result</h2>
      <div class="out" data-at="2"><span class="lbl">stayed in the sandbox</span>
        ${M("res", "3 issue bodies, comments", 5400)}
        ${M("res", "3 Linear responses", 1800)}
        ${M("res", "Slack response", 250)}
      </div>
      ${win([
        M("sys", "system prompt + run_code", 1500),
        userP0,
        M("call", scriptLines, 250, 'data-at="1"'),
        M("res", resultP0, 30, 'data-at="2" style="transition-delay:.4s"'),
        M("reply", replyP0, 40, 'data-at="3"'),
      ].join(""), [1520, 0, 0])}
      ${legend}`,
  });

  // ---- Problem 2, stated on its own ----
  Deck.add({
    id: "a2-problem-2",
    section: "talk",
    kind: "statement kit-problem",
    notes: [
      "Code mode fixes the round trips. But it makes a new problem. To write that program, the model has to know what it can call: every API's functions, their arguments, their types.",
    ],
    html: `<div class="kicker">Problem 2</div><h2>To write the code, it needs every API's docs</h2>`,
  });

  // ---- 15c to 15d: the prompt as a stack of labelled blocks, then the real thing ----
  // block heights are proportional to tokens (min 44px so a label fits); estimates from the old deck
  const STK = [
    ["sys", "system instructions", 1500, 70, null],
    ["api", "GitHub API · 715 functions", 121000, 262, 1],
    ["api", "Stripe API · 504", 85300, 185, 2],
    ["api", "Slack API · 89", 15100, 44, 2],
    ["api", "332 more functions", 55900, 121, 3],
    ["look", "search, describe", 200, 44, "s1"],
    ["lres", "3 declarations, looked up", 900, 60, "s2"],
    ["user", "user message", 20, 50, null],
  ];
  const stkCss = `${css}
    <style>
      .stk h2.t{font-size:66px;width:620px;line-height:1.1}
      .stk .tok{position:absolute;left:140px;top:560px}
      .stk .tok b{display:block;font:500 120px/1 var(--sans);color:var(--ink);letter-spacing:-.03em;font-variant-numeric:tabular-nums}
      .stk .tok span{display:block;margin-top:14px;font:400 30px/1 var(--sans);color:var(--muted)}
      .stk .win{position:absolute;left:820px;top:150px;width:500px;height:820px;border:1.6px solid var(--rule);border-radius:20px;background:var(--panel);padding:16px}
      .stk .win>.lbl{position:absolute;left:0;top:-44px;font-size:22px}
      .stk .row{position:relative;height:var(--h);margin-bottom:8px;transition:height .9s var(--ease),margin .9s var(--ease)}
      .stk .row.off{height:0;margin-bottom:0}
      .stk .b{height:100%;box-sizing:border-box;border:1.6px solid var(--node);border-radius:8px;background:var(--bg);overflow:hidden;
        background-image:repeating-linear-gradient(to bottom,transparent 0 12px,var(--rule) 12px 18px);background-clip:content-box;padding:12px 18px;
        transition:opacity .6s var(--ease)}
      .stk .row.off .b{opacity:0;border-width:0;padding:0}
      .stk .api .b{background-color:var(--yellow);border-color:var(--yellow-b);background-image:repeating-linear-gradient(to bottom,transparent 0 12px,#F4DE8A 12px 18px)}
      .stk .look .b,.stk .lres .b{background-color:var(--lime);border-color:var(--lime-b);background-image:repeating-linear-gradient(to bottom,transparent 0 12px,#DDEDB4 12px 18px)}
      .stk .user .b{background-color:var(--blue);border-color:var(--blue-b);background-image:none}
      .stk .tag{position:absolute;left:calc(100% + 34px);top:50%;transform:translateY(-50%);white-space:nowrap;display:flex;align-items:center;gap:14px;
        font:400 26px/1.2 var(--sans);color:var(--body);transition:opacity .6s var(--ease)}
      .stk .tag::before{content:"";width:22px;height:1.6px;background:var(--edge)}
      .stk .tag small{font:400 22px/1 var(--mono);color:var(--faint);margin-left:4px}
      .stk .api .tag{color:var(--yellow-t)}
      .stk .look .tag,.stk .lres .tag{color:var(--lime-t)}
      .stk .user .tag{color:var(--blue-t)}
      .stk .row.off .tag{opacity:0}
    </style>`;
  const kTok = (n) => (n >= 10000 ? "~" + Math.round(n / 1000) + "k" : fmt(n));
  // onFor(i): null leaves row i out, "x" starts it hidden, "" shows it
  const stack = (onFor) => `
    <div class="win"><span class="lbl">context window</span>
      ${STK.map(([cls, label, n, h], i) => {
        const on = onFor(i);
        return on === null ? "" : `<div class="row ${cls}${on ? " off" : ""}" style="--h:${h}px">
          <div class="b"></div><div class="tag">${label}<small>${kTok(n)}</small></div></div>`;
      }).join("")}
    </div>`;
  const tokCounter = (vals) => (el, k) => { el.querySelector(".tok b").textContent = fmt(vals[Math.min(k, vals.length - 1)]); };
  // rows that start hidden carry "off"; onStep toggles it per row index
  const offOn = (el, k, shownAt) => el.querySelectorAll(".row").forEach((r, i) => {
    const at = shownAt[i];
    if (at !== undefined) r.classList.toggle("off", !at(k));
  });

  Deck.add({
    id: "a2-cw-docs",
    section: "talk",
    kind: "a2 stk",
    notes: [
      "How does the model know <code>github.search_issues</code> exists, or what <code>create_issue</code> takes? Here's the prompt as blocks. System instructions at the top: who you are, how to answer. The user's message at the bottom.",
      "Someone has to tell the model what it can call. The simple answer: put every API's declarations in the prompt. GitHub alone is 715 functions, about 121,000 tokens.",
      "Stripe, another 85,000. Slack, 15,000.",
      "And everything else: Linear, Sentry, S3. 1,640 functions, about 278,800 tokens, before the model writes a line. And it's re-sent on every model call. (The old deck's numbers, about 170 tokens a function.)",
    ],
    onStep: (el, k) => {
      tokCounter([1520, 122520, 222920, 278820])(el, k);
      offOn(el, k, { 1: (k) => k >= 1, 2: (k) => k >= 2, 3: (k) => k >= 2, 4: (k) => k >= 3 });
    },
    html: `${stkCss}
      <div class="kicker">Problem 2</div>
      <h2 class="t">Where do the API docs go?</h2>
      <div class="tok"><b>1,520</b><span>tokens in the prompt</span></div>
      ${stack((i) => (i >= 5 && i <= 6 ? null : i >= 1 && i <= 4 ? "x" : ""))}`,
  });

  // 15c': the real prompt, the agent's own NextStep (baml_src/agent/agent_prompt.baml) with ${api} filled in.
  // The format is exactly what api_text() renders; GitHub, Stripe and Slack are the story's example APIs.
  const esc = (t) => t.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
  const kw = (t) => esc(t).replace(/\b(function|client|prompt)\b/g, '<span class="k">$1</span>');
  const PL = [
    ["w", kw("function NextStep(history: Turn[], api: string) -> Step {")],
    ["w", kw("    client: Model")],
    ["w", kw("    prompt: `")],
    ["i", '        <span class="v">${role("system")}</span>'],
    ["i", "        You are a friendly assistant. You get things done by"],
    ["i", "        writing small BAML programs. Your code can call:"],
    ["g", '        <span class="d">/// Opens an issue. Returns its number and URL.</span>'],
    ["g", "        " + kw("function github.create_issue(repo: string, title: string) -> github.Issue")],
    ["g", '        <span class="d">// … 714 more github functions</span>'],
    ["g", '        <span class="d">/// Charges a customer, in cents.</span>'],
    ["g", "        " + kw("function stripe.create_charge(customer: string, amount: int) -> stripe.Charge")],
    ["g", '        <span class="d">// … 503 more stripe functions</span>'],
    ["g", '        <span class="d">/// Posts a message to a channel.</span>'],
    ["g", "        " + kw("function slack.post(channel: string, text: string) -> slack.Message")],
    ["g", '        <span class="d">// … 88 more, then 332 from linear, sentry, s3, …</span>'],
    ["u", '        <span class="v">${role("user")}</span>'],
    ["u", "        File a Linear ticket for each p0 bug, then tell #eng."],
    ["w", "    `"],
    ["w", "}"],
  ].map(([c, h]) => [c, h.replace(/^ +/, (m) => m.slice(0, 8))]);
  const LH = 37, PT = 26;
  const ptags = [
    [3, 5, "i", "system instructions", 1],
    [6, 8, "g", "API docs · GitHub", 2],
    [9, 11, "g", "API docs · Stripe", 2],
    [12, 14, "g", "API docs · Slack, …", 2],
    [15, 16, "u", "user message", 1],
  ];
  Deck.add({
    id: "a2-cw-prompt",
    section: "talk",
    kind: "a2 rp",
    notes: [
      "And here's what that looks like for real. This is the workshop agent's own prompt, <code>NextStep</code> in <code>agent_prompt.baml</code>, with the <code>${api}</code> slot filled in. Each API function is written out as a BAML declaration: a doc comment, then the signature. That's exactly the format our <code>api_text</code> renders; GitHub, Stripe and Slack are the example from before.",
      "Label the parts. The system instructions. Then the API docs, one block per API. Then the user's message.",
      "Three functions shown here. In the real prompt it's 1,640 of them, about 278,800 tokens, and the user's message sits at the very bottom.",
    ],
    html: `${css}
      <style>
        .rp .kicker{top:84px}
        .rp h2.t{top:120px;font-size:62px}
        .rp .src{position:absolute;margin:0;left:140px;top:236px;width:1290px;background:var(--code-bg);border-radius:16px;padding:${PT}px 26px;
          font:400 23px/${LH}px var(--mono);color:var(--body)}
        .rp .src .l{display:block;white-space:pre;margin:0 -12px;padding:0 12px;border-radius:6px;transition:background .5s var(--ease),color .5s var(--ease)}
        .rp .src .w{color:var(--muted)}
        .rp .src .k{color:var(--accent)}
        .rp .src .v{color:#15577A}
        .rp .src .d{color:var(--faint)}
        .rp .src .g.hot{background:var(--yellow)}
        .rp .ptag{position:absolute;left:1462px;display:flex;align-items:center;gap:16px;font:400 25px/1.2 var(--sans);color:var(--body)}
        .rp .ptag i{flex:none;width:5px;align-self:stretch;border-radius:3px;background:var(--node)}
        .rp .ptag.g{color:var(--yellow-t)} .rp .ptag.g i{background:var(--yellow-b)}
        .rp .ptag.u{color:var(--blue-t)} .rp .ptag.u i{background:var(--blue-b)}
        .rp .cnt{position:absolute;right:140px;top:150px;text-align:right;font:500 44px/1 var(--sans);color:var(--yellow-t);font-variant-numeric:tabular-nums}
        .rp .cnt span{display:block;margin-top:10px;font:400 22px/1 var(--sans);color:var(--muted)}
      </style>
      <div class="kicker">agent_prompt.baml</div>
      <h2 class="t">278,800 tokens before it writes a line</h2>
      <pre class="src">${PL.map(([c, h]) => `<span class="l ${c}" ${c === "g" ? 'data-on="2:hot"' : ""}>${h}</span>`).join("")}</pre>
      ${ptags.map(([a, b, c, label, at]) => `<div class="ptag ${c}" data-at="${at}" style="top:${236 + PT + a * LH}px;height:${(b - a + 1) * LH}px"><i></i>${label}</div>`).join("")}`,
  });

  // 15d: search and describe, the same stack
  Deck.add({
    id: "a2-cw-search",
    section: "talk",
    kind: "a2 stk",
    notes: [
      "So don't put the docs in the prompt.",
      "Give the model two lookup tools instead: <code>search</code> finds tools and APIs by keyword, <code>describe</code> returns the full declaration of one. The prompt only says they exist. The catalog sits outside the context, all 278,800 tokens of it.",
      "The model pulls in what it needs, when it needs it. For the p0 task: describe three functions, search_issues, create_issue and post. About 900 tokens of declarations, once. This is chapter 8 of the workshop: we build exactly these two functions.",
    ],
    onStep: (el, k) => {
      tokCounter([278820, 1720, 2620])(el, k);
      offOn(el, k, { 1: (k) => k < 1, 2: (k) => k < 1, 3: (k) => k < 1, 4: (k) => k < 1, 5: (k) => k >= 1, 6: (k) => k >= 2 });
    },
    html: `${stkCss}
      <div class="kicker">Fix 2: search and describe</div>
      <h2 class="t">Don't dump the docs. Search and describe.</h2>
      <div class="tok"><b>278,820</b><span>tokens in the prompt</span></div>
      ${stack((i) => (i >= 5 && i <= 6 ? "x" : ""))}`,
  });

  // 15e: the guide's chapter 8 run (page/workshop.src.html, #search-run)
  Deck.add({
    id: "a2-cw-lookup",
    section: "talk",
    kind: "a2 cw",
    notes: [
      "A real run, from chapter 8 of the workshop. The request doesn't say how to send email: send email to vbv@... that there's food in the fridge. Before chapter 8, the agent's real reply was: I don't have an email tool, give me the endpoint. <a href=\"#search-run\">Guide 8.3</a>.",
      "Now the model looks it up. Its first program is one line: <code>host.describe(\"mail\")</code>. A lookup, in yellow.",
      "The result is the declaration we wrote down for the mail API: the URL, the body, the replies. About a hundred tokens, and only because this task needs it.",
      "Its second program calls the API: <code>host.http_request</code>, a POST to <code>/mail/send</code>. An action, in white.",
      "The real response: 200, sent.",
      "And the reply. It's a fake mail API, so nothing was delivered. Three model calls, about 2,000 tokens in the window. The lookup cost a little, once. (Token counts are estimates.)",
    ],
    onStep: counter([[1720, 0, 0], [1760, 1, 1720], [1870, 1, 1720], [1990, 2, 3590], [2010, 2, 3590], [2060, 3, 5600]]),
    html: `${cwCss}
      <style>.cw .cat .m.hit{opacity:1;background:var(--yellow);border-color:var(--yellow-b);color:var(--yellow-t)}</style>
      <div class="kicker">The context window · chapter 8</div>
      <h2 class="t">In practice: look it up, then call it</h2>
      <div class="out cat"><span class="lbl">the workshop's catalog</span>
        ${M("res", "host.http_request", "")}
        ${M("res", "tools.pokemon_types", "")}
        ${M("res", "mail.send", "", 'data-on="1-2:hit"')}
        ${M("res", "baml.fs, baml.http, …", "")}
      </div>
      ${win([
        M("sys", "system prompt + search, describe", 1700),
        M("user", "send email to vbv@boundaryml.com that theres food in fridge.", 20),
        M("look", 'run_code: host.describe("mail")', 40, 'data-at="1"'),
        M("lres", ["POST http://127.0.0.1:4321/mail/send", '{"to": string, "subject": string, "body": string}', '200 {"status": "sent", "to": string}'], 110, 'data-at="2"'),
        M("call", ['run_code: host.http_request(".../mail/send",', '  method = "POST", headers = {...}, body = body)'], 120, 'data-at="3"'),
        M("res", '200 {"status":"sent","to":"vbv@boundaryml.com"}', 20, 'data-at="4"'),
        M("reply", "I sent the email to vbv@boundaryml.com through the workshop's mail API …", 50, 'data-at="5"'),
      ].join(""), [1720, 0, 0])}
      ${legend}`,
  });

  // 15f: three totals, same p0 task
  const totals = [
    ["Tool calling", 43130, "6 calls · every step in context", ""],
    ["Code mode, docs in the prompt", 557920, "2 calls · 278,800 of docs each", "bad"],
    ["Code mode, search + describe", 7360, "3 calls · a 900-token lookup", "good"],
  ];
  Deck.add({
    id: "a2-cw-compare",
    section: "talk",
    kind: "a2 cmp",
    notes: [
      "Totals for the same p0 task, tokens sent over the whole run. Tool calling: about 43,000, because every step in between, and every result, goes through the model's context. And that's with three tool schemas; a few MCP servers would add their catalogs to every call.",
      "Code mode with every API's docs in the prompt: about 558,000. Two model calls, but each carries 278,800 tokens of docs. Dumped docs cost every turn.",
      "Code mode with search and describe: about 7,400. One extra model call to look up three declarations, about 900 tokens, once. Lookups cost a little. (All estimates at about 4 characters a token; the 278,800 is the old deck's number.)",
    ],
    html: `${css}
      <style>
        .cmp .tiles{position:absolute;left:140px;right:140px;top:420px;display:grid;grid-template-columns:repeat(3,1fr);gap:28px}
        .cmp .tile{border:1.6px solid var(--rule);border-radius:20px;padding:36px 40px 40px;background:var(--bg)}
        .cmp .tile .k{font:500 22px/1.2 var(--sans);letter-spacing:.06em;text-transform:uppercase;color:var(--faint);min-height:54px}
        .cmp .tile .v{font:500 110px/1 var(--sans);color:var(--ink);margin-top:26px;font-variant-numeric:tabular-nums;letter-spacing:-.03em}
        .cmp .tile .u{font:400 26px/1 var(--sans);color:var(--muted);margin-top:12px}
        .cmp .tile .d{font:400 22px/1.3 var(--mono);color:var(--muted);margin-top:30px}
        .cmp .track{height:22px;border-radius:999px;background:var(--raised);border:1.6px solid var(--rule);margin-top:30px;overflow:hidden}
        .cmp .track i{display:block;height:100%;min-width:8px;border-radius:999px;background:var(--node)}
        .cmp .tile.good{background:var(--lime);border-color:var(--lime-b)}
        .cmp .tile.good .v,.cmp .tile.good .d,.cmp .tile.good .u{color:var(--lime-t)}
        .cmp .tile.good .track{background:var(--bg);border-color:var(--lime-b)}
        .cmp .tile.good .track i{background:var(--lime-b)}
      </style>
      <div class="kicker">Tokens sent, same task</div>
      <h2 class="t">Lookups cost a little.<br>Dumped docs cost every turn.</h2>
      <div class="tiles">
        ${totals.map(([k, v, d, cls], i) => `
          <div class="tile ${cls}" data-at="${i}">
            <div class="k">${k}</div>
            <div class="v">${v >= 100000 ? Math.round(v / 1000) + "k" : (v / 1000).toFixed(v >= 10000 ? 0 : 1) + "k"}</div>
            <div class="u">tokens sent</div>
            <div class="track"><i style="width:${(v / 557920) * 100}%"></i></div>
            <div class="d">${d}</div>
          </div>`).join("")}
      </div>`,
  });

  // ---- In the wild: after the full code-mode + search/describe arc ----
  const ewCss = `
    <style>
      .ew .kicker{position:absolute;left:140px;top:84px}
      .ew h2.t{top:140px}
      .ew .shot{background:#fff}
      .ew .src{font-size:22px}
      .ew span.src{color:var(--faint)}
    </style>`;
  Deck.add({
    id: "a2-everyone",
    section: "talk",
    kind: "a2 ew",
    notes: [
      "Everyone's doing it. Claude Code workflows: Claude writes a JavaScript orchestration script, and <code>agent()</code>, <code>parallel()</code> and <code>phase()</code> are its tools. Bun rewrote itself in Rust with one of these, running for 11 days.",
    ],
    html: `${css}${ewCss}
      <div class="kicker">Everyone's doing it</div>
      <h2 class="t">Claude Code writes workflow scripts</h2>
      <div class="shot" style="left:376px;top:258px;width:1168px;height:735px;background:#272A33" data-zoom='{"0":[0,0,1,1]}'>
        <img src="assets/claude-workflow.webp" alt="A Claude Code workflow script with phase(), parallel() and agent() calls">
      </div>
      <span class="src" style="left:376px;top:1006px">Claude Code workflow script</span>`,
  });

  Deck.add({
    id: "a2-everyone-armin",
    section: "talk",
    kind: "a2 ew",
    notes: [
      "Coding harnesses run code all the time, sometimes in ridiculous ways. Armin Ronacher watched an agent use Bash to run Python to run Node.js to invoke PowerShell.",
    ],
    html: `${css}${ewCss}
      <div class="kicker">Everyone's doing it</div>
      <h2 class="t">Sometimes in ridiculous ways</h2>
      <div class="shot" style="left:140px;top:440px;width:1640px;height:320px;background:#283450" data-zoom='{"0":[0,0,1,1]}'>
        <img src="assets/armin-powershell.webp" alt="Since it was already doing that, it used Bash to run Python to then run Node.js to then use Node.js to invoke PowerShell.">
      </div>
      <span class="src" style="left:140px;top:776px">Armin Ronacher</span>`,
  });

  // ---- Anthropic's programmatic tool calling, hop by hop ----
  // [step, path, label, label x, label y, anchor]
  const hops = [
    [0, "M524 424 L894 410", "① tools + allowed_callers", 690, 398, "middle"],
    [1, "M1100 478 L1100 692", "② Python", 1118, 592, "start"],
    [1, "M894 752 L526 738", "③ tool_use · paused", 690, 727, "middle"],
    [2, "M526 784 L894 800", "④ tool_result", 690, 832, "middle"],
    [3, "M1480 692 L1480 478", "⑤ stdout", 1498, 592, "start"],
    [3, "M894 448 L526 460", "⑥ answer", 690, 490, "middle"],
  ];
  Deck.add({
    id: "a2-ptc",
    section: "talk",
    kind: "a2 ptc",
    notes: [
      "And the model providers built it in. Anthropic's programmatic tool calling: your server sends the task and your tools, each marked with <code>allowed_callers</code> so code can call it.",
      "Claude writes Python, and it runs in Anthropic's code execution container. When the code calls one of your tools, the container pauses and the API returns a <code>tool_use</code> block with a <code>caller</code> field.",
      "Your server runs the tool and replies with <code>tool_result</code> blocks only, on the same container id. The script resumes.",
      "The script's stdout goes to Claude, and Claude answers. The rows never entered its context, only stdout. Notice where everything lives: the loop, the sandbox and the script are at Anthropic. Your server just answers tool calls. That's the trade: easy, but it's their loop.",
    ],
    html: `${css}
      <style>
        .ptc .proc{left:860px;top:290px;width:920px;height:640px}
        .ptc .node{width:760px}
        .ptc .node b{font-size:30px}
        .ptc pre{margin:14px 0 0;font:400 20px/1.55 var(--mono);color:var(--body)}
        .ptc pre i{font-style:normal;color:var(--accent)}
        .ptc svg.edges text{font:400 20px var(--mono);fill:var(--muted)}
        .ptc svg.edges path{marker-end:url(#a2-ah)}
        .ptc svg.edges path.on{marker-end:url(#a2-ah-on)}
        .ptc svg.edges text.on{fill:var(--ink)}
      </style>
      <div class="kicker">In the wild</div>
      <h2 class="t">Convenient—but it's their loop</h2>
      <div class="proc"><span class="lbl">Anthropic API</span></div>
      <div class="node" style="left:140px;top:380px;width:380px;height:480px"><b>your server</b>
        <small>runs the tool<br>returns tool_result</small>
        <small style="margin-top:22px;color:var(--faint)">no loop · no sandbox<br>never sees the script</small></div>
      <div class="node" style="left:900px;top:360px"><b>Claude</b><small>writes Python that calls your tools · owns the loop</small></div>
      <div class="node" style="left:900px;top:700px"><b>code execution container</b>
        <pre>rows = <i>await</i> query_database({"sql": ...})
top = sorted(rows, key=...)[:5]
print(top)</pre></div>
      <svg class="edges" viewBox="0 0 1920 1080">
        <defs>
          <marker id="a2-ah" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="5" markerHeight="5" orient="auto-start-reverse"><path d="M0 0 L10 5 L0 10 z" fill="#BDBDBB" stroke="none"/></marker>
          <marker id="a2-ah-on" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="5" markerHeight="5" orient="auto-start-reverse"><path d="M0 0 L10 5 L0 10 z" fill="#1E1E1E" stroke="none"/></marker>
        </defs>
        ${hops.map(([at, d, l, x, y, a]) => `
          <path d="${d}" data-at="${at}" data-on="${at}-${at}:on"/>
          <text x="${x}" y="${y}" text-anchor="${a}" data-at="${at}" data-on="${at}-${at}:on">${l}</text>`).join("")}
      </svg>`,
  });

  Deck.add({
    id: "a2-terrifying",
    section: "talk",
    kind: "statement a2cat",
    notes: [
      "So with code mode, the model writes the program at runtime. Your software does whatever the model decided it should do today. That's incredibly dynamic.",
      "And that's terrifying. A string from a language model is now code running next to your secrets, your database and your users' data. We come back to this in Act 4: what you still control once the agent writes the code.",
    ],
    html: `
      <style>
        @font-face{font-family:"Excalifont";src:url("assets/fonts/Excalifont-Latin.woff2") format("woff2");font-display:block}
        .a2cat h2{max-width:900px;margin-bottom:190px}
        .a2cat img{position:absolute;right:140px;top:240px;height:600px;border-radius:14px}
        .a2cat .dyn{position:relative;display:inline-block}
        .a2cat .dyn svg{position:absolute;left:-1%;top:22%;width:100%;height:50%;overflow:visible;pointer-events:none}
        .a2cat .dyn path{fill:none;stroke:var(--ink);stroke-width:8;stroke-linecap:round;stroke-linejoin:round;
          stroke-dasharray:1;stroke-dashoffset:1;transition:stroke-dashoffset .5s var(--ease)}
        .a2cat .dyn path+path{transition-delay:.35s}
        .a2cat .dyn.on path{stroke-dashoffset:0}
        .a2cat .hand{position:absolute;left:-2%;top:118%;white-space:nowrap;font:400 120px/1 "Excalifont",var(--sans);color:var(--ink);
          transform:rotate(-5deg);transform-origin:left center;opacity:0;transition:opacity .5s var(--ease) .8s}
        .a2cat .dyn.on .hand{opacity:1}
      </style>
      <div class="kicker">&nbsp;</div>
      <h2>Your software is now very <span class="dyn" data-on="1:on">dynamic<svg viewBox="0 0 420 60" preserveAspectRatio="none">
        <path pathLength="1" d="M4 30 C 70 22, 140 38, 210 28 S 340 22, 414 32"/>
        <path pathLength="1" d="M10 44 C 90 36, 170 50, 260 40 S 370 36, 408 44"/>
        </svg><span class="hand">terrifying</span></span>.</h2>
      <img data-at="1" src="assets/terrified-cat.webp" alt="A cat with a pursed, worried face">`,
  });
})();
