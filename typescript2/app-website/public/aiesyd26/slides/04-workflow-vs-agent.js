// Act 1: static workflow vs agent (Rung 0). Loaded right after the cold open + harness slide.
(() => {
  Deck.title("act-1", "talk", "Act 1", "Static workflow vs agent", [
    "So if the harness is the program around the model, how much of the work should your code decide ahead of time, and how much should the model decide?",
  ]);

  // Shared layout: a kicker and a heading at the top, a figure below. Arrowheads are per-slide
  // markers (ids must be unique in the document).
  const css = `
    <style>
      .a3 .kicker{position:absolute;left:140px;top:110px}
      .a3 h2{position:absolute;left:140px;top:150px;font-size:76px;line-height:1.1}
      .a3 svg.edges marker path{fill:var(--edge);stroke:none}
      .a3 svg.edges g.on path{stroke:var(--ink)}
      .a3 .node{text-align:center}
      .a3 .node.err{border-color:var(--bad);box-shadow:0 0 0 6px #F9E3DF}
      .a3 .node.err b{color:var(--bad)}
      .a3 .node.dim{opacity:.3}
      .a3 .ask{position:absolute;left:140px;top:290px}
      .a3 .ask .bubble{font-size:40px;max-width:1300px}
    </style>`;
  const arrowDefs = (id) => `<defs><marker id="${id}" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="4" markerHeight="4" orient="auto-start-reverse"><path d="M0 0 L10 5 L0 10 z"/></marker></defs>`;

  // ---- 16: static workflow or agent? ----
  Deck.add({
    id: "workflow-or-agent",
    section: "talk",
    kind: "a3 a3wfa",
    notes: [
      "Two ways to build with a model. On the left, a static workflow: you write the steps ahead of time, classify the request, fill a template, send it. The model only fills in blanks.",
      "On the right, an agent: a loop where the model picks the next step, runs a tool, looks at the result and decides again. Same model. The difference is who decides what happens next.",
    ],
    html: `${css}
      <style>
        .a3wfa .panel{position:absolute;top:330px;height:560px;width:800px}
        .a3wfa .p1{left:140px}
        .a3wfa .p2{left:980px}
        .a3wfa .panel>.lbl{position:absolute;left:32px;top:30px}
        .a3wfa .node{width:200px;padding:18px 14px}
        .a3wfa .node b{font-size:28px}
        .a3wfa .node small{font-size:22px}
        .a3wfa .big{width:260px}
      </style>
      <div class="kicker">&nbsp;</div>
      <h2>Two ways to build with a model</h2>
      <div class="panel p1"><span class="lbl">static workflow</span></div>
      <div class="panel p2" data-at="1"><span class="lbl">agent</span></div>
      <svg class="edges" viewBox="0 0 1920 1080">${arrowDefs("a3ah-wfa")}
        <line x1="380" y1="612" x2="413" y2="612" marker-end="url(#a3ah-wfa)"/>
        <line x1="640" y1="612" x2="673" y2="612" marker-end="url(#a3ah-wfa)"/>
        <g data-at="1">
          <path d="M1170 552 C 1170 440, 1590 440, 1590 544" marker-end="url(#a3ah-wfa)"/>
          <path d="M1590 668 C 1590 780, 1170 780, 1170 676" marker-end="url(#a3ah-wfa)"/>
          <text x="1380" y="430" text-anchor="middle">call a tool</text>
          <text x="1380" y="815" text-anchor="middle">see the result</text>
        </g>
      </svg>
      <div class="node" style="left:180px;top:552px"><b>classify</b><small>intent</small></div>
      <div class="node" style="left:420px;top:552px"><b>template</b><small>fill blanks</small></div>
      <div class="node" style="left:680px;top:552px"><b>send</b><small>mail.send</small></div>
      <div class="node hot big" style="left:1040px;top:552px" data-at="1"><b>model</b><small>picks next step</small></div>
      <div class="node big" style="left:1460px;top:552px" data-at="1"><b>tools</b><small>http, code</small></div>`,
  });

  // ---- 16a: the autonomy ladder ----
  Deck.add({
    id: "autonomy-ladder",
    section: "talk",
    kind: "a3 lad",
    notes: [
      "Here's the map for the rest of the talk: the autonomy ladder. Think of the levels of self-driving cars. Level 0, you drive. At the top, there's no steering wheel. Rung 0 is the static workflow: you write every step.",
      "Rung 1: an agent that picks one tool per turn. Tool calling, MCP. That's next, in Act 2.",
      "Rung 2: it writes the whole program. Code mode. The second half of Act 2.",
      "Rung 3: it keeps its code and edits it, and edits its own harness. Our ARC agent and Prime Agent, in Act 3.",
      "Rung 4: it decides almost everything, even its own prompt and tools. Freehand. Each rung up, you hand over more of the how. This act asks why you'd ever leave rung 0.",
    ],
    html: `${css}
      <style>
        .lad .a3l .lad-agent{opacity:0;transition:opacity .45s var(--ease)}
        .lad .a3l.agents .lad-agent{opacity:1}
        .lad .a3l .ladder::before,.lad .a3l .rung.wf::before{transition:opacity .45s var(--ease)}
        .lad .a3l:not(.agents) .ladder::before,.lad .a3l:not(.agents) .rung.wf::before{opacity:0}
      </style>
      <div class="kicker">&nbsp;</div>
      <h2>The autonomy ladder</h2>
      <div class="a3l" data-on="1:agents">
        ${Deck.ladder({ cur: 0, style: "left:140px;top:280px;width:1100px",
          attrs: { 1: 'data-at="1"', 2: 'data-at="2"', 3: 'data-at="3"', 4: 'data-at="4"' } })}
      </div>`,
  });

  // ---- 17-20: the growing workflow ----
  // The three steps sit in one row; 18-20 reuse the row so slides cross-fade in place.
  const ROW = [["classify", 300], ["template", 760], ["send", 1220]];
  const ROW_Y = 560, NODE_W = 340;
  const rowNodes = (subs, on = ["", "", ""]) => ROW.map(([t, x], i) =>
    `<div class="node main" style="left:${x}px;top:${ROW_Y}px;width:${NODE_W}px" ${on[i]}><b>${t}</b><small>${subs[i]}</small></div>`).join("");
  const rowEdges = (attrs = ["", ""]) => [0, 1].map((i) =>
    `<line x1="${ROW[i][1] + NODE_W + 8}" y1="${ROW_Y + 59}" x2="${ROW[i + 1][1] - 10}" y2="${ROW_Y + 59}" ${attrs[i]}/>`).join("");
  // the labels the classifier may pick from: the developer wrote this list ahead of time
  const LABELS = ["meeting_notes", "invoice_reminder", "follow_up"];
  const labelList = (attrs = {}, wrap = "") => `<div class="lbls" ${wrap}><span class="lbl">labels you wrote</span>
    ${LABELS.map((l) => `<span class="lab" ${attrs[l] || ""}>${l}</span>`).join("")}</div>`;
  const wfCss = `
    <style>
      .a3wf .node.main b{font-size:34px}
      .a3wf .done{position:absolute;left:1600px;top:${ROW_Y + 30}px;font-size:30px;padding:14px 22px}
      .a3wf .done.ok{background:var(--lime);border-color:var(--lime-b);color:var(--lime-t)}
      .a3wf .why{position:absolute;left:760px;top:${ROW_Y + 160}px;width:${NODE_W}px;text-align:center;font:500 30px/1.3 var(--sans);color:var(--bad)}
      .a3wf .lbls{position:absolute;left:300px;top:${ROW_Y + 146}px;width:${NODE_W}px;display:flex;flex-direction:column;align-items:center;gap:12px}
      .a3wf .lbls .lbl{margin-bottom:2px}
      .a3wf .lab{font:400 24px/1 var(--mono);color:var(--body);border:1.6px solid var(--node);background:var(--bg);border-radius:999px;padding:10px 20px;
        transition:background .4s var(--ease),border-color .4s var(--ease),color .4s var(--ease),opacity .4s var(--ease)}
      .a3wf .lab.pick{background:var(--lime);border-color:var(--lime-b);color:var(--lime-t)}
      .a3wf .lab.no{opacity:.4}
    </style>`;

  Deck.add({
    id: "wf-steps",
    section: "talk",
    kind: "a3 a3wf",
    notes: [
      "A static workflow. Say we're building an email assistant. You write every step ahead of time.",
      "Step one: classify the request. The model picks one label from a list you wrote, like meeting notes or invoice reminder.",
      "Step two: pick the template for that label and let the model fill in the blanks.",
      "Step three: send it. Predictable, cheap, easy to test. For the inputs you planned for, this is great.",
    ],
    html: `${css}${wfCss}
      <div class="kicker">An email assistant</div>
      <h2>Rung 0: you write every step</h2>
      <svg class="edges" viewBox="0 0 1920 1080">${arrowDefs("a3ah-s17")}
        ${rowEdges(['data-at="2" marker-end="url(#a3ah-s17)"', 'data-at="3" marker-end="url(#a3ah-s17)"'])}
      </svg>
      ${rowNodes(["pick a label", "fill the blanks", "mail.send"], ['data-at="1"', 'data-at="2"', 'data-at="3"'])}
      ${labelList({}, 'data-at="1"')}`,
  });

  const askEdge = (id) => `<path d="M330 400 C 330 480, 470 480, 470 ${ROW_Y - 12}" marker-end="url(#${id})"/>`;

  Deck.add({
    id: "wf-bob",
    section: "talk",
    kind: "a3 a3wf",
    notes: [
      "Here's a request it was built for: email Bob the meeting notes.",
      "Classify: that's the meeting notes label.",
      "Template: the meeting notes template, with Bob's name and today's notes filled in.",
      "Send.",
      "Done. It works every time, and you can test every path.",
    ],
    html: `${css}${wfCss}
      <div class="kicker">Static workflow</div>
      <div class="ask"><span class="bubble user">Email Bob the meeting notes</span></div>
      <svg class="edges" viewBox="0 0 1920 1080">${arrowDefs("a3ah-s18")}
        <g data-on="1:on">${askEdge("a3ah-s18")}</g>
        ${rowEdges(['marker-end="url(#a3ah-s18)" data-on="2:on"', 'marker-end="url(#a3ah-s18)" data-on="3:on"'])}
        <line x1="1568" y1="${ROW_Y + 59}" x2="1588" y2="${ROW_Y + 59}" data-at="4" class="on" marker-end="url(#a3ah-s18)"/>
      </svg>
      ${rowNodes(["→ meeting_notes", "meeting_notes.txt", "mail.send(bob)"], ['data-on="1:new"', 'data-on="2:new"', 'data-on="3:new"'])}
      ${labelList({ meeting_notes: 'data-on="1:pick"' })}
      <span class="chip done ok" data-at="4">✓ sent</span>`,
  });

  Deck.add({
    id: "wf-hn",
    section: "talk",
    kind: "a3 a3wf",
    notes: [
      "Now a request nobody planned for: email Bob today's top Hacker News stories, and skip the crypto ones.",
      "Classify: which label is this? It isn't meeting notes. It isn't an invoice reminder. The classifier has to pick one of your labels anyway.",
      "There's no branch for it. No step fetches Hacker News, no step filters out crypto. The workflow can't do it, however good the model is.",
    ],
    html: `${css}${wfCss}
      <div class="kicker">Static workflow</div>
      <div class="ask"><span class="bubble user">Email Bob today's top HN stories. Skip crypto.</span></div>
      <svg class="edges" viewBox="0 0 1920 1080">${arrowDefs("a3ah-s19")}
        ${askEdge("a3ah-s19")}
        ${rowEdges(['marker-end="url(#a3ah-s19)"', 'marker-end="url(#a3ah-s19)"'])}
      </svg>
      ${rowNodes(["→ ???", "?", "?"], ['data-on="1:err"', 'data-on="1:dim"', 'data-on="1:dim"'])}
      ${labelList(Object.fromEntries(LABELS.map((l) => [l, 'data-on="1:no"'])))}
      <div class="why" data-at="2">no branch for this</div>`,
  });

  // 20: branches pile on. Four waves, then the original three steps light up inside the mess.
  // Twig = [label, x, y]; edges join a twig to a row node or an earlier twig.
  const rnd = ((a) => () => { a |= 0; a = (a + 0x6d2b79f5) | 0; let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t; return ((t ^ (t >>> 14)) >>> 0) / 4294967296; })(20);
  const twigW = (l) => l.length * 13.3 + 36;
  const center = ([l, x, y]) => [x + twigW(l) / 2, y + 26];
  const rowC = ROW.map(([, x]) => [x + NODE_W / 2, ROW_Y + 59]);
  const waves = [
    [["hn_digest?", 300, 790], ["fetch_hn_top", 600, 790], ["skip_crypto", 930, 790], ["format_list", 1260, 790]],
    [["has_attachment?", 160, 320], ["lang != en?", 520, 300], ["translate", 820, 360], ["is_reply?", 1060, 300],
      ["thread_lookup", 1300, 380], ["cc_manager?", 1580, 470]],
  ];
  const w3 = ["retry_429", "rate_limit", "parse_html", "dedupe", "unsubscribe?", "pii_check", "too_long?", "summarize",
    "fallback_template", "timezone", "is_internal?", "escalate", "html_or_text?", "signature?", "out_of_office?", "bcc?"];
  const w4 = ["regex_v2", "regex_v3", "TODO: fix", "edge_case_17", "if user == bob", "legacy_flow", "is_weekend?", "holiday?",
    "retry_again", "slack_too?", "needs_approval?", "currency?", "csv_or_pdf?", "max_len", "emoji?", "spam?", "draft_only?",
    "urgent?", "dup_check", "locale", "hotfix_0412", "special_case_bob", "edge_case_18", "v2_router", "classify_again", "is_hn?"];
  const scatter = (labels) => labels.map((l) => [l, Math.round(150 + rnd() * (1600 - twigW(l))), Math.round(280 + rnd() * 700)]);
  waves.push(scatter(w3), scatter(w4));
  const curve = ([x1, y1], [x2, y2]) => {
    const dx = (x2 - x1) / 2;
    return `M${x1.toFixed(0)} ${y1.toFixed(0)} C ${(x1 + dx).toFixed(0)} ${y1.toFixed(0)}, ${(x2 - dx).toFixed(0)} ${y2.toFixed(0)}, ${x2.toFixed(0)} ${y2.toFixed(0)}`;
  };
  let twigs = "", twigEdges = "";
  const seen = [...rowC];
  waves.forEach((wave, w) => {
    wave.forEach((tw, i) => {
      const c = center(tw);
      let from, to;
      if (w === 0) { from = i === 0 ? rowC[0] : center(wave[i - 1]); to = i === wave.length - 1 ? rowC[2] : null; }
      else { from = seen[Math.floor(rnd() * seen.length)]; to = w >= 2 ? seen[Math.floor(rnd() * seen.length)] : rowC[1 + Math.floor(rnd() * 2)]; }
      twigEdges += `<path d="${curve(from, c)}" data-at="${w}"/>`;
      if (to) twigEdges += `<path d="${curve(c, to)}" data-at="${w}"/>`;
      twigs += `<div class="twig" style="left:${tw[1]}px;top:${tw[2]}px" data-at="${w}" data-on="${w}-${w}:new 4:dim">${tw[0]}</div>`;
    });
    wave.forEach((tw) => seen.push(center(tw)));
  });

  Deck.add({
    id: "wf-branches",
    section: "talk",
    kind: "a3 a3wf grow",
    notes: [
      "So you add a branch. A new label, hn_digest. Fetch the top stories, filter out crypto, format a list, send. Fine. One more test.",
      "Then the next request: it has an attachment. It's in German. It's a reply to a thread. Cc my manager. Another branch for each.",
      "Then the API rate-limits you, the HTML is weird, someone wants it in Slack too, someone wants a draft first. More branches.",
      "And every one of these was a real request from a real user. You can still ship it. Nobody can read it.",
      "Remember when this was three steps? They're still in there. Every new kind of input is a code change, a review and a deploy.",
    ],
    html: `${css}${wfCss}
      <style>
        .grow h2 span{display:inline-block}
        .grow .twig{position:absolute;font:400 22px/1 var(--mono);color:var(--body);background:var(--bg);border:2px solid var(--node);
          border-radius:10px;padding:13px 16px;white-space:nowrap;box-shadow:var(--shadow);transition:background .35s var(--ease),border-color .35s var(--ease),opacity .45s var(--ease),transform .45s var(--ease)}
        .grow .twig.new{background:var(--lime);border-color:var(--lime-b);color:var(--lime-t)}
        .grow .twig.dim{opacity:.18}
        .grow svg.edges .tw path{stroke-width:2px}
        .grow svg.edges .tw.dim{opacity:.25}
        .grow .node.main{z-index:2}
        .grow .node.main.hot{z-index:3}
      </style>
      <div class="kicker">Static workflow</div>
      <h2>Add a branch.<span data-at="1">&nbsp;And another.</span><span data-at="2">&nbsp;And another.</span></h2>
      <svg class="edges" viewBox="0 0 1920 1080">${arrowDefs("a3ah-s20")}
        <g class="tw" data-on="4:dim">${twigEdges}</g>
        ${rowEdges(['marker-end="url(#a3ah-s20)"', 'marker-end="url(#a3ah-s20)"'])}
      </svg>
      ${twigs}
      ${rowNodes(["pick a label", "fill the blanks", "mail.send"], ['data-on="4:hot"', 'data-on="4:hot"', 'data-on="4:hot"'])}`,
  });

  // ---- 21 ----
  Deck.add({
    id: "cant-predict",
    section: "talk",
    kind: "statement",
    notes: [
      "That's the problem with static workflows. They're fine for the inputs you predicted. Users send the long tail: the requests you didn't think of. You can't write a branch for every input. There's a benchmark built around exactly this idea.",
    ],
    html: `<h2>You can't predict every input</h2>`,
  });

  // ---- 22-23: ARC ----
  // ARC-AGI-1 task a5313dff (training set): fill every closed red shape with blue.
  // From ~/aie-sydney-demos/4-arc-agent/tasks/a5313dff.json. Colours are ARC's own palette.
  const PAL = ["#000000", "#0074D9", "#FF4136", "#2ECC40", "#FFDC00", "#AAAAAA", "#F012BE", "#FF851B", "#7FDBFF", "#870C25"];
  const TASK = {
    train: [
      { i: ["00000000", "02222200", "02000200", "02020200", "02000200", "02222200", "00000000", "00000000"],
        o: ["00000000", "02222200", "02111200", "02121200", "02111200", "02222200", "00000000", "00000000"] },
      { i: ["00020000", "02020000", "00020000", "22222220", "00200020", "00202020", "00200020", "00222220"],
        o: ["00020000", "02020000", "00020000", "22222220", "00211120", "00212120", "00211120", "00222220"] },
      { i: ["000222220000", "000200020000", "000202022220", "000200020020", "000222220020", "000200020020",
        "000202022220", "000200020000", "000222220000", "000000022222", "000000020002", "000000020202"],
        o: ["000222220000", "000211120000", "000212122220", "000211121120", "000222221120", "000211121120",
          "000212122220", "000211120000", "000222220000", "000000022222", "000000020002", "000000020202"] },
    ],
    test: {
      i: ["002222200", "002000200", "002000200", "222222200", "200020000", "202020000", "200022222", "222220000", "000020000"],
      o: ["002222200", "002111200", "002111200", "222222200", "211120000", "212120000", "211122222", "222220000", "000020000"],
    },
  };
  // a grid: one <i> per cell. `from` (optional) is the grid the cells start as; cells that differ
  // recolour from from to rows when the grid gets the class "solved".
  const grid = (rows, cell, { from = null, attrs = "" } = {}) => {
    let k = 0;
    const cells = rows.map((row, r) => row.split("").map((v, c) => {
      const a = from ? from[r][c] : v;
      if (a === v) return `<i style="background:${PAL[v]}"></i>`;
      return `<i class="chg" style="--a:${PAL[a]};--b:${PAL[v]};transition-delay:${(k++) * 45}ms"></i>`;
    }).join("")).join("");
    return `<div class="ag" style="grid-template-columns:repeat(${rows[0].length},${cell}px);grid-auto-rows:${cell}px" ${attrs}>${cells}</div>`;
  };
  const arcCss = `
    <style>
      .arc .ag{display:grid;gap:1px;background:#555;border:1px solid #555;width:max-content;height:max-content}
      .arc .ag i{display:block}
      .arc .ag i.chg{background:var(--a);transition:background .4s var(--ease)}
      .arc .ag.solved i.chg{background:var(--b)}
      .arc .pair{display:flex;align-items:center;gap:22px}
      .arc .to{font:400 44px/1 var(--sans);color:var(--edge)}
    </style>`;
  const pair = (p, cell, attrs = "") => `<div class="pair" ${attrs}>${grid(p.i, cell)}<span class="to">→</span>${grid(p.o, cell)}</div>`;

  Deck.add({
    id: "arc-what",
    section: "talk",
    kind: "a3 arc arcw",
    notes: [
      "ARC: the Abstraction and Reasoning Corpus. François Chollet, 2019. Each task is a few example pairs of coloured grids, input and output. Here's the first pair of a real task.",
      "A second pair. Same hidden rule, different grid.",
      "And a third, bigger one. Nobody tells you the rule. You have to work it out from these three examples. Take a second.",
    ],
    html: `${css}${arcCss}
      <style>
        .arcw .row{position:absolute;left:140px;right:140px;top:360px;height:420px;display:flex;justify-content:space-between;align-items:center}
        .arcw .pair{background:var(--panel);border-radius:14px;padding:24px;gap:16px}
        .arcw .to{font-size:36px}
        .arcw .lbls{position:absolute;left:140px;top:830px}
      </style>
      <div class="kicker">ARC-AGI-1</div>
      <h2>ARC: a benchmark you can't hardcode</h2>
      <div class="row">
        ${pair(TASK.train[0], 20)}
        ${pair(TASK.train[1], 20, 'data-at="1"')}
        ${pair(TASK.train[2], 20, 'data-at="2"')}
      </div>
      <span class="lbls lbl">task a5313dff · input → output</span>`,
  });

  // the open region at rows 4-5, cols 5-8 of the test grid: looks like a box, isn't closed
  const TC = 48;
  Deck.add({
    id: "arc-guess",
    section: "talk",
    kind: "a3 arc arcg",
    notes: [
      "Here's the test input. What's the output? (Let people guess.)",
      "Every closed red shape gets filled with blue. A five-year-old gets this from three examples.",
      "And notice this corner: it looks like a box, but it's open on the right, so it stays black. The rule is about closed shapes, and you learned that from three examples too. No branch for this was written ahead of time.",
    ],
    html: `${css}${arcCss}
      <style>
        .arcg .ex{position:absolute;left:140px;top:310px;display:flex;flex-direction:column;gap:28px}
        .arcg .ex .pair{gap:16px}
        .arcg .ex .to{font-size:32px}
        .arcg .test{position:absolute;left:760px;top:380px;display:flex;align-items:center;gap:40px}
        .arcg .test .to{font-size:64px}
        .arcg .out{position:relative}
        .arcg .q{position:absolute;inset:0;display:grid;place-items:center}
        .arcg .q span{width:120px;height:120px;border-radius:999px;background:var(--bg);border:2.4px solid var(--node);
          display:grid;place-items:center;font:500 72px/1 var(--serif);color:var(--ink);box-shadow:var(--shadow)}
        .arcg .mk{position:absolute;border:5px solid var(--yellow-b);border-radius:10px;background:rgba(253,242,199,.14)}
        .arcg .lb{position:absolute;top:-44px;left:0}
      </style>
      <div class="kicker">ARC-AGI-1</div>
      <h2>Try one: guess the rule</h2>
      <div class="ex">${TASK.train.map((p) => pair(p, 18)).join("")}</div>
      <div class="test">
        <div class="out"><span class="lb lbl">test input</span>${grid(TASK.test.i, TC)}</div>
        <span class="to">→</span>
        <div class="out"><span class="lb lbl">output</span>${grid(TASK.test.o, TC, { from: TASK.test.i, attrs: 'data-on="1:solved"' })}
          <div class="q" data-until="0"><span>?</span></div>
          <div class="mk" data-at="2" style="left:${5 * (TC + 1) - 4}px;top:${4 * (TC + 1) - 4}px;width:${4 * (TC + 1) + 9}px;height:${2 * (TC + 1) + 9}px"></div>
        </div>
      </div>`,
  });

  // the meme, right after the room tries the puzzle
  Deck.add({
    id: "news-for-you",
    section: "talk",
    kind: "meme nfy",
    notes: [
      "(Pause.) Got it?",
    ],
    html: `
      <style>.nfy img{position:absolute;left:50%;top:50%;transform:translate(-50%,-50%);width:1500px;height:auto;border-radius:12px}</style>
      <img src="assets/news-for-you.webp" alt="I have news for you">`,
  });

  Deck.add({
    id: "arc-measures",
    section: "talk",
    kind: "statement",
    notes: [
      "That's the point of ARC. Chollet's 2019 paper, On the Measure of Intelligence, argues that skill on a task you've trained for says little: you can buy skill with data. Intelligence is how quickly you pick up a new skill from a few examples. Every task in the hidden test set is new. You can't memorise your way through it, and you can't write a branch for each one ahead of time. Or can you?",
    ],
    html: `<div class="kicker">François Chollet · 2019</div><h2>It measures learning, not knowing</h2>`,
  });

  // ---- 25-26: icecuber ----
  // The 42 functions registered in icecuber's DSL (top-quarks/ARC-solution, src/brute2.cpp), in source order.
  const FNS = ["filterCol", "eraseCol", "colShape", "compress", "getPos", "getSize", "hull", "toOrigin", "Fill", "interior",
    "border", "center", "majCol", "rigid", "count", "smear", "makeBorder", "makeBorder2", "compress2", "connect", "spreadCols",
    "half", "Move", "embed", "wrap", "broadcast", "repeat", "mirror", "cut", "splitCols", "splitAll", "splitColumns",
    "splitRows", "insideMarked", "gravity", "pickMax", "pickUnique", "composeGrowing", "stackLine", "myStack", "pickMaxes", "pickNotMaxes"];
  const CHAIN = ["cut", "pickMax", "compress", "rigid"];

  Deck.add({
    id: "icecuber-dsl",
    section: "talk",
    kind: "a3 ice",
    notes: [
      "In 2020 Kaggle ran the first ARC competition. The winner, Johan Sokrates Wind, team name icecuber, did what a good engineer does: he hand-solved about 200 tasks and wrote down every image operation he needed. Cut the image into objects. Keep one colour. Crop to the content. Rotate.",
      "42 functions in C++, 142 transforms once you count their variants: every colour, every rotation.",
      "Then a brute-force search: try chains of up to four transforms, and keep the ones that reproduce every training pair. That's a workflow, written by hand, with a search on top. It's very good engineering. (Source: the solution's own write-up, github.com/top-quarks/ARC-solution.)",
    ],
    html: `${css}
      <style>
        .ice .fns{position:absolute;left:140px;right:140px;top:300px;display:flex;flex-wrap:wrap;gap:12px}
        .ice .fns .chip{font:400 24px/1 var(--mono);color:var(--body);background:var(--bg);padding:11px 16px;transition:all .35s var(--ease)}
        .ice .fns .chip.hot{border-color:var(--accent);color:var(--accent);background:var(--accent-soft)}
        .ice .fns.faded .chip:not(.hot){opacity:.35}
        .ice .chain{position:absolute;left:140px;top:720px;display:flex;align-items:center;gap:18px;font:400 30px/1 var(--mono);color:var(--ink)}
        .ice .chain .x{color:var(--muted)}
        .ice .chain .step{border:2.4px solid var(--accent);background:var(--accent-soft);color:var(--accent);border-radius:12px;padding:14px 20px}
        .ice .chain .ar{color:var(--edge)}
        .ice .chain .lbl{margin-left:24px}
      </style>
      <div class="kicker">icecuber · Kaggle 2020</div>
      <h2>2020 winner: 142 hand-written transforms</h2>
      <div class="fns" data-on="2:faded">
        ${FNS.map((f, i) => `<span class="chip" ${i < 14 ? "" : 'data-at="1"'} ${CHAIN.includes(f) ? 'data-on="2:hot"' : ""}>${f}</span>`).join("")}
      </div>
      <div class="chain" data-at="2"><span class="x">image</span>${CHAIN.map((f) => `<span class="ar">→</span><span class="step">${f}</span>`).join("")}<span class="lbl">up to 4 deep</span></div>`,
  });

  // run time by search depth, from the write-up: depth 3 is ~15x depth 2, depth 4 ~20x depth 3
  const DEPTH = [["depth 2", 1, "1×"], ["depth 3", 15, "15×"], ["depth 4", 300, "300×"]];
  Deck.add({
    id: "icecuber-score",
    section: "talk",
    kind: "a3 ice2",
    notes: [
      "The result: a private leaderboard score of 0.794. Kaggle's metric was top-3 error on the hidden test set: three guesses per test output, and an output counts as solved if any guess is exactly right. So 0.794 error means 20.6% solved. First place. (Sources: the write-up, ARC-solution_documentation.pdf in github.com/top-quarks/ARC-solution, \"Private leaderboard score: 0.794, place: 1st\"; the top-3 metric as described in Mitchell, arXiv 2102.10717. ARC Prize rounds it to 20%.)",
      "And then a ceiling. Every new transform multiplies the search. In his write-up, going from depth 2 to depth 3 is about 15 times slower, and depth 4 another 20 times. At depth 4 only about half the tasks finish inside Kaggle's 9-hour limit. More hand-written knowledge, more search, a few more tasks. Three years later the best ARCathon score was 30% (ARC Prize, arcprize.org/history).",
    ],
    html: `${css}
      <style>
        .ice2 .stat{position:absolute;left:140px;top:330px;width:620px;border:1.6px solid var(--rule);border-radius:20px;padding:44px 52px 48px;background:var(--bg)}
        .ice2 .stat .k{font:500 24px/1 var(--sans);letter-spacing:.08em;text-transform:uppercase;color:var(--faint)}
        .ice2 .stat .v{font:500 170px/1 var(--sans);color:var(--ink);margin-top:34px;font-variant-numeric:tabular-nums;letter-spacing:-.03em}
        .ice2 .stat .d{font:400 30px/1.3 var(--mono);color:var(--muted);margin-top:22px}
        .ice2 .bars{position:absolute;left:840px;right:140px;top:330px;height:480px;padding:40px 48px;overflow:hidden}
        .ice2 .bars .lbl{display:block;margin-bottom:40px}
        .ice2 .br{display:grid;grid-template-columns:150px 1fr;align-items:center;gap:20px;margin-bottom:44px}
        .ice2 .br .n{font:400 28px/1 var(--mono);color:var(--body)}
        .ice2 .br .t{position:relative;height:64px}
        .ice2 .br .f{position:absolute;left:0;top:0;bottom:0;border-radius:8px;background:var(--node);min-width:8px}
        .ice2 .br.last .f{background:var(--yellow);border:2px solid var(--yellow-b);border-right:none;border-radius:8px 0 0 8px}
        .ice2 .br .v{position:absolute;top:50%;transform:translateY(-50%);font:500 30px/1 var(--sans);color:var(--ink);font-variant-numeric:tabular-nums}
        .ice2 .foot{font:400 24px/1.3 var(--mono);color:var(--yellow-t);margin-top:-10px;padding-left:170px}
      </style>
      <div class="kicker">icecuber · Kaggle 2020</div>
      <h2>20.6%.<span data-at="1"> Then a ceiling.</span></h2>
      <div class="stat"><div class="k">Private leaderboard · 1st</div><div class="v">0.794</div><div class="d">top-3 error</div></div>
      <div class="bars panel" data-at="1">
        <span class="lbl">run time by search depth</span>
        ${DEPTH.map(([n, v, t], i) => `<div class="br ${i === 2 ? "last" : ""}"><span class="n">${n}</span>
          <span class="t"><span class="f" style="width:${Math.min(v * 2.6, 760)}px"></span>
          <span class="v" style="left:${i === 2 ? 20 : Math.max(v * 2.6, 8) + 16}px">${t}</span></span></div>`).join("")}
        <div class="foot">half the tasks finish in 9 h</div>
      </div>`,
  });

  // ---- 27-29: the bitter lesson ----
  Deck.add({
    id: "bitter-lesson",
    section: "talk",
    kind: "statement bl",
    notes: [
      "This is an old story in AI. Rich Sutton wrote it up in 2019 as the bitter lesson. (incompleteideas.net/IncIdeas/BitterLesson.html)",
      "His first line, near enough: over 70 years of AI research, general methods that leverage computation are ultimately the most effective, and by a large margin.",
    ],
    html: `
      <style>
        .bl .stack{display:grid}
        .bl .stack>*{grid-area:1/1}
        .bl blockquote{margin:0;font:500 80px/1.15 var(--serif);color:var(--ink);letter-spacing:-.015em;max-width:1500px;text-wrap:balance}
      </style>
      <div class="kicker">Rich Sutton · 2019</div>
      <div class="stack">
        <h2 data-until="0">The bitter lesson</h2>
        <blockquote data-at="1" data-anim="fade">“General methods that leverage computation are ultimately the most effective.”</blockquote>
      </div>`,
  });

  // one figure: performance against compute. Curve paths checked numerically: they cross near (1257, 515).
  const HAND = "M220 880 C 380 600 560 520 820 510 S 1400 520 1700 545";
  const GEN = "M220 905 C 760 900 1000 820 1180 600 S 1500 390 1740 370";
  Deck.add({
    id: "bitter-curves",
    section: "talk",
    kind: "a3 bc",
    notes: [
      "Here's the shape of it. Across the bottom, compute. Up the side, how well it works.",
      "Hand-built knowledge first. You put in what you know about the problem, and it works right away. Chess programs full of chess knowledge.",
      "General methods, search and learning, start worse. But they get better with every bit of compute you give them.",
      "And at some point they cross. Chess in 1997: Deep Blue's massive search beat Kasparov. Go, twenty years later. Speech recognition: statistics beat hand-written rules about phonemes. Vision: learned features beat edges and hand-made features.",
      "Sutton's version of the hand-built curve has three parts. First, it helps, in the short term. It's satisfying, too: it's your knowledge in there.",
      "Then it plateaus. You can keep adding rules, like icecuber's transforms, and each one buys less.",
      "Then it gets in the way. The structure you built is the thing stopping it from using more compute. That's exactly what happens to the static workflow from earlier: every branch is a piece of hand-written knowledge about what users will ask.",
    ],
    html: `${css}
      <style>
        .bc .panel{position:absolute;left:140px;right:140px;top:290px;bottom:70px}
        .bc h2 .ph{display:inline-block}
        .bc svg.edges .ax{stroke:var(--node);stroke-width:2.4px}
        .bc svg.edges .cv{stroke-width:7px;stroke-dasharray:1;stroke-dashoffset:1;opacity:0;transition:stroke-dashoffset 1.4s var(--ease),opacity .2s}
        .bc svg.edges .cv.go{stroke-dashoffset:0;opacity:1}
        .bc svg.edges .hand{stroke:var(--yellow-b)}
        .bc svg.edges .gen{stroke:var(--ink)}
        .bc svg.edges text.cl{font:500 30px var(--sans)}
        .bc svg.edges text.hl{fill:var(--yellow-t)}
        .bc svg.edges text.gl{fill:var(--ink)}
        .bc svg.edges text.ann{font:500 28px var(--sans);fill:var(--yellow-t)}
        .bc svg.edges .brk{stroke:var(--yellow-t);stroke-width:2.4px}
        .bc svg.edges circle.x{fill:var(--bg);stroke:var(--ink);stroke-width:3px}
        .bc svg.edges .ax-l{font:500 22px var(--sans);fill:var(--faint);letter-spacing:.06em}
      </style>
      <div class="kicker">The bitter lesson</div>
      <h2 data-until="3">Compute beats hand-written knowledge</h2>
      <h2><span class="ph" data-at="4">Helps,</span> <span class="ph" data-at="5">then plateaus,</span> <span class="ph" data-at="6">then gets in the way</span></h2>
      <div class="panel"></div>
      <svg class="edges" viewBox="0 0 1920 1080">
        <path class="ax" d="M220 360 L220 940 L1760 940"/>
        <text class="ax-l" x="1760" y="980" text-anchor="end">COMPUTE →</text>
        <text class="ax-l" x="196" y="360" text-anchor="end" transform="rotate(-90 196 360)">HOW WELL IT WORKS →</text>
        <path class="cv hand" pathLength="1" d="${HAND}" data-on="1:go"/>
        <text class="cl hl" x="300" y="560" data-at="1">hand-built</text>
        <path class="cv gen" pathLength="1" d="${GEN}" data-on="2:go"/>
        <text class="cl gl" x="1740" y="345" text-anchor="end" data-at="2">general methods</text>
        <circle class="x" cx="1257" cy="515" r="14" data-at="3"/>
        <g data-at="4"><path class="brk" d="M260 820 L260 834 L560 834 L560 820"/><text class="ann" x="410" y="874" text-anchor="middle">helps</text></g>
        <g data-at="5"><path class="brk" d="M760 470 L760 456 L1180 456 L1180 470"/><text class="ann" x="970" y="440" text-anchor="middle">plateaus</text></g>
        <g data-at="6"><path class="brk" d="M1640 392 L1640 526"/><path class="brk" d="M1626 392 L1654 392 M1626 526 L1654 526"/>
          <text class="ann" x="1620" y="610" text-anchor="end">gets in the way</text></g>
      </svg>`,
  });

  // ---- 30-31: ARC-AGI-3 ----
  Deck.add({
    id: "arc3-page",
    section: "talk",
    kind: "a3 a3p",
    notes: [
      "And here's where ARC went next. ARC-AGI-3, launched in March: hundreds of small video games. That's the screen from the cold open.",
      "No instructions. You get dropped into a game you've never seen.",
      "No rules. You find out what the buttons do by pressing them.",
      "No goals. You don't even know what winning looks like until you've won a level. (Play a level at arcprize.org/arc-agi/3 if there's time, or have a short recording ready.)",
    ],
    html: `${css}
      <style>
        .a3p h2{font-size:64px}
        .a3p h2 .ph{display:inline-block}
        .a3p .shot{left:140px;top:270px;width:1640px;height:660px}
        .a3p .src{left:140px;top:948px}
      </style>
      <div class="kicker">ARC Prize</div>
      <h2>ARC-AGI-3:<span class="ph" data-at="1">&nbsp;no instructions,</span><span class="ph" data-at="2">&nbsp;no rules,</span><span class="ph" data-at="3">&nbsp;no goals</span></h2>
      <div class="shot" data-zoom='{"0":[0.13,0.16,0.75,0.52]}'>
        <img src="screenshots/arc-agi-3-page.webp" alt="ARC-AGI-3: the first interactive reasoning benchmark designed to measure human-like intelligence in AI agents">
      </div>
      <a class="src" href="https://arcprize.org/arc-agi/3" target="_blank">arcprize.org/arc-agi/3</a>`,
  });

  Deck.add({
    id: "no-workflow",
    section: "talk",
    kind: "statement",
    notes: [
      "You can't write a workflow for a game you've never seen. No list of branches, no 142 transforms. The program has to work out what to do while it's running. That's an agent. So let's go up the ladder and see how far it goes.",
    ],
    html: `<h2>You can't write a workflow for a game you've never seen</h2>`,
  });
})();
