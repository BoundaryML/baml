// Workshop chapters 11 to 15 (section "repair"), chapter 16, the summary, and the Q&A slide ("qa").
// Every prompt, command and transcript here is from page/workshop.src.html (sections 11 to 16).
// Own pieces, scoped under .c3: a transcript replay (.c3-rp) and a sequence diagram (.c3-seq),
// both scrolling up as steps add messages (onStep: scroll).
(() => {
  const g = (a) => `<a href="#${a}">#${a}</a>`;

  // ---- shared styles
  const css = `<style>
    .c3 .c3-rp{position:absolute;background:var(--panel);border-radius:20px;overflow:hidden;display:flex;flex-direction:column}
    .c3 .c3-bar{flex:none;display:flex;align-items:center;gap:14px;padding:16px 26px;border-bottom:1.6px solid var(--rule);background:var(--bg);font:400 20px/1 var(--sans);color:var(--muted)}
    .c3 .c3-bar .dot{width:12px;height:12px;border-radius:50%;background:var(--accent);opacity:.7}
    .c3 .c3-vp{position:relative;flex:1;overflow:hidden}
    .c3 .c3-track{position:relative;display:flex;flex-direction:column;gap:14px;padding:22px 28px 28px;transition:transform .6s var(--ease)}
    .c3 .c3-t{font:400 24px/1.45 var(--sans);flex:none}
    .c3 .c3-t.user{align-self:flex-end;max-width:80%;background:var(--blue);color:var(--blue-t);padding:12px 20px;border-radius:22px 22px 6px 22px}
    .c3 .c3-t.note{display:flex;align-items:center;gap:16px;font-size:19px;color:var(--muted)}
    .c3 .c3-t.note::before,.c3 .c3-t.note::after{content:"";flex:1;border-top:1.6px dashed var(--edge)}
    .c3 .c3-t.step{border:2px solid var(--rule);border-radius:14px;background:var(--bg);overflow:hidden}
    .c3 .c3-t .h{display:flex;align-items:baseline;gap:14px;padding:12px 18px;font-size:22px;line-height:1.35;color:var(--body)}
    .c3 .c3-t .k{flex:none;font:500 17px/1 var(--mono);padding:6px 10px;border-radius:7px;background:var(--raised);color:var(--muted);border:1.6px solid var(--rule)}
    .c3 .c3-t .f{margin-left:auto;font:400 17px/1.4 var(--mono);color:var(--faint);white-space:nowrap}
    .c3 .c3-t.step .code{border-radius:0;border-top:1.6px solid var(--rule)}
    .c3 .c3-t.step .code pre{padding:10px 18px 12px 40px}
    .c3 .c3-t.edit{border-color:var(--lime-b)}.c3 .c3-t.edit .k{background:var(--lime);color:var(--lime-t);border-color:var(--lime-b)}
    .c3 .c3-t.ask{border-color:var(--yellow-b)}.c3 .c3-t.ask .k{background:var(--yellow);color:var(--yellow-t);border-color:var(--yellow-b)}
    .c3 .c3-t.mem{border-color:var(--accent-b)}.c3 .c3-t.mem .k{background:var(--accent-soft);color:var(--accent);border-color:var(--accent-b)}
    .c3 .c3-t.res{font:400 19px/1.5 var(--mono);padding:10px 16px;border-radius:10px;margin-top:-6px;white-space:pre-wrap;word-break:break-word}
    .c3 .c3-t.res::before{font-family:var(--sans);font-weight:600;margin-right:10px}
    .c3 .c3-t.res.ok{background:#EEF6E8;color:#2F5E22}.c3 .c3-t.res.ok::before{content:"\\2713"}
    .c3 .c3-t.res.err{background:#FDECEA;color:var(--bad)}.c3 .c3-t.res.err::before{content:"\\2715"}
    .c3 .c3-t.res.wait{background:var(--yellow);color:var(--yellow-t)}.c3 .c3-t.res.wait::before{content:"\\23F8"}
    .c3 .c3-t.reply{color:var(--ink);max-width:92%}
    .c3 .c3-t.reply mark{background:var(--lime);color:var(--lime-t);padding:0 4px;border-radius:4px}
    .c3 .c3-t .h code,.c3 .c3-t.reply code,.c3 .c3-t.note code{font-size:.88em;background:var(--code-bg);padding:1px 7px;border-radius:6px}
    .c3 .ln[data-d]{position:relative}
    .c3 .ln[data-d="+"]{background:#EEF6E8}.c3 .ln[data-d="-"]{background:#FDECEA}
    .c3 .ln[data-d]::before{content:attr(data-d);position:absolute;left:-20px;color:var(--muted)}
    .c3 .c3-cap{position:absolute;left:140px;bottom:44px;font:400 20px/1.3 var(--sans);color:var(--faint)}

    .c3 .c3-seq{position:absolute;left:140px;width:1640px;background:var(--panel);border-radius:20px;overflow:hidden}
    .c3 .c3-seq .hd{position:absolute;top:22px;width:250px;margin-left:-125px;text-align:center;padding:10px 12px;border:2.4px solid var(--node);border-radius:14px;background:var(--bg);box-shadow:var(--shadow);z-index:2}
    .c3 .c3-seq .hd b{display:block;font:500 24px/1.2 var(--sans);color:var(--ink)}
    .c3 .c3-seq .hd small{display:block;margin-top:2px;font:400 17px/1.2 var(--mono);color:var(--faint);white-space:nowrap}
    .c3 .c3-seq svg{position:absolute;left:0;top:0;overflow:visible;pointer-events:none}
    .c3 .c3-seq .life{stroke:var(--node);stroke-dasharray:3 9;stroke-width:2.4px}
    .c3 .c3-seq .c3-vp{position:absolute;left:0;right:0;top:100px;bottom:0;-webkit-mask-image:linear-gradient(transparent 0,#000 40px);mask-image:linear-gradient(transparent 0,#000 40px)}
    .c3 .c3-seq .c3-track{display:block;padding:0}
    .c3 .c3-seq .m{fill:none;stroke:var(--muted);stroke-width:2.4px;transition:stroke .3s,opacity .45s var(--ease)}
    .c3 .c3-seq .m.back{stroke-dasharray:9 8}
    .c3 .c3-seq .ml{position:absolute;display:flex;align-items:baseline;gap:8px;justify-content:center;font:400 21px/1.3 var(--sans);color:var(--body);white-space:nowrap}
    .c3 .c3-seq .ml.self{justify-content:flex-start}
    .c3 .c3-seq .ml code{font:400 18px/1.3 var(--mono);padding:3px 9px;border-radius:7px;background:var(--bg);border:1.6px solid var(--rule)}
    .c3 .c3-seq .ml.cur{color:var(--ink);font-weight:500}
    .c3 .c3-seq .ml.cur code{background:var(--accent-soft);color:var(--accent);border-color:var(--accent-b)}
    .c3 .c3-seq .ml.val code{background:var(--yellow);border-color:var(--yellow-b);color:var(--yellow-t)}
    .c3 .c3-seq .bd{position:absolute;left:30px;right:30px;display:flex;align-items:center;gap:18px;font:500 19px/1 var(--sans);color:var(--muted)}
    .c3 .c3-seq .bd::before,.c3 .c3-seq .bd::after{content:"";flex:1;border-top:2px dashed var(--edge)}
    .c3 .c3-seq .bd span{background:var(--panel);padding:6px 4px}
  </style>`;

  // scroll each .c3-vp so the last message shown on step k is in view
  const scroll = (el, k) => el.querySelectorAll(".c3-vp").forEach((vp) => {
    const tr = vp.firstElementChild;
    let bottom = 0;
    tr.querySelectorAll("[data-at]").forEach((e) => {
      if (!(e instanceof HTMLElement)) return;
      if (+e.dataset.at <= k && !(e.dataset.until !== undefined && k > +e.dataset.until)) bottom = Math.max(bottom, e.offsetTop + e.offsetHeight);
    });
    const pad = vp.closest(".c3-seq") ? 60 : 26;
    tr.style.transform = `translateY(${-Math.max(0, bottom + pad - vp.clientHeight)}px)`;
  });

  // ---- a transcript, like the guide's .transcript, at slide scale. Items: { t, at, ... }
  const attrs = (m) => [m.at !== undefined ? `data-at="${m.at}"` : "", m.until !== undefined ? `data-until="${m.until}"` : "",
    m.on ? `data-on="${m.on}"` : "", m.delay ? `style="transition-delay:${m.delay}ms"` : ""].join(" ");
  const item = (m) => {
    const a = attrs(m);
    if (m.t === "step") {
      return `<div class="c3-t step ${m.cls || ""}" ${a}><div class="h"><span class="k">${m.k}</span><span>${m.why}</span>${m.f ? `<span class="f">${m.f}</span>` : ""}</div>${m.code || ""}</div>`;
    }
    return `<div class="c3-t ${m.t} ${m.cls || ""}" ${a}>${m.html}</div>`;
  };
  const replay = (title, items, style) => `
    <div class="c3-rp replay" style="${style}">
      <div class="c3-bar"><span class="dot"></span>${title}</div>
      <div class="c3-vp"><div class="c3-track">${items.map(item).join("")}</div></div>
    </div>`;

  // ---- a sequence diagram, like the guide's .seq. rows: [a, b, kind, label, step] or ["band", label, step]
  const seq = ({ lanes, rows, top = 262, height = 770, rowH = 58, id }) => {
    const W = 1640, n = lanes.length;
    const X = (i) => Math.round((i + 0.5) * (W / n));
    const Y = (i) => 36 + i * rowH + 38; // the arrow's y, in the track
    const trackH = 24 + rows.length * rowH + 40;
    let svg = "", lbl = "";
    rows.forEach((r, i) => {
      const y = Y(i);
      if (r[0] === "band") {
        const at = r[2];
        lbl += `<div class="bd" style="top:${y - 34}px" data-at="${at}"><span>${r[1]}</span></div>`;
        return;
      }
      const [a, b, kind, t, at] = r;
      const cls = kind.split(" ");
      const on = `data-on="${at}-${at}:cur"`;
      const extra = cls.filter((c) => c === "val").join(" ");
      if (a === b) {
        const x = X(a);
        svg += `<path class="m" d="M${x + 4} ${y - 30} h40 a13 13 0 0 1 13 13 v8 a13 13 0 0 1 -13 13 h-34" marker-end="url(#c3-ar-${id})" data-at="${at}" ${on}/>`;
        lbl += `<div class="ml self ${extra}" style="left:${x + 72}px;top:${y - 36}px" data-at="${at}" ${on}>${t}</div>`;
      } else {
        const d = b > a ? 1 : -1;
        svg += `<line class="m ${cls.includes("back") ? "back" : ""}" x1="${X(a) + d * 5}" y1="${y}" x2="${X(b) - d * 10}" y2="${y}" marker-end="url(#c3-ar-${id})" data-at="${at}" ${on}/>`;
        const l = Math.min(X(a), X(b)), w = Math.abs(X(b) - X(a));
        lbl += `<div class="ml ${extra}" style="left:${l}px;width:${w}px;top:${y - 46}px" data-at="${at}" ${on}>${t}</div>`;
      }
    });
    return `
      <style>.c3 #c3-seq-${id} .m.cur{stroke:var(--accent);marker-end:url(#c3-arc-${id})}</style>
      <div class="c3-seq replay" id="c3-seq-${id}" style="top:${top}px;height:${height}px">
        <svg width="${W}" height="${height}" viewBox="0 0 ${W} ${height}">
          ${lanes.map((_, i) => `<line class="life" x1="${X(i)}" y1="90" x2="${X(i)}" y2="${height}"/>`).join("")}
        </svg>
        ${lanes.map(([t, s], i) => `<div class="hd" style="left:${X(i)}px"><b>${t}</b><small>${s}</small></div>`).join("")}
        <div class="c3-vp"><div class="c3-track" style="height:${trackH}px">
          <svg width="${W}" height="${trackH}" viewBox="0 0 ${W} ${trackH}">
            <defs><marker id="c3-ar-${id}" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="5" markerHeight="5" orient="auto"><path d="M0 0 L10 5 L0 10 z" fill="#6B6866"/></marker>
              <marker id="c3-arc-${id}" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="5" markerHeight="5" orient="auto"><path d="M0 0 L10 5 L0 10 z" fill="#6D2EA3"/></marker></defs>
            ${svg}
          </svg>
          ${lbl}
        </div></div>
      </div>`;
  };

  const code = (name, opts = {}) => Deck.code(name, { size: 19, ...opts });

  // =====================================================================================
  // Chapter 11: Repair a broken tool
  // =====================================================================================
  const P11a = 'Save a tool named send_email(to: string, subject: string, body: string) that sends an email through our mail API: POST http://127.0.0.1:4321/mail/send with JSON {"to", "subject", "body"}. Then email team@example.com the current top story on Hacker News.';
  const P11b = "Email team@example.com the current top story on Hacker News.";

  Deck.chapter(11, [
    `Now the agent starts looking after itself, and we decide what it still can't do on its own. First up: a tool breaks. Guide: ${g("repair")}.`,
  ]);
  Deck.problem(11, "APIs change. Saved tools don't.", [
    "Our agent improves itself by saving tools. But a saved tool is code, and the APIs under it change. A tool can break overnight, and nobody is there to fix it.",
    `So in this chapter we break one on purpose and watch the agent fix it. Guide: ${g("repair")}.`,
  ]);
  Deck.add({
    id: "ch11-arch", section: "repair", kind: "head",
    notes: [
      "Here's the system as it stands. This chapter adds no box. Outlined in purple: the agent loop, the sandbox and the toolbox. Everything we need to repair a tool is already in there.",
      `We flip a switch on our fake mail API: it now wants a <code>User-Agent</code> header. <code>baml.http</code> sends none by default, so every tool written before the switch breaks. (${g("mail-tool")})`,
      "The self-repair loop: the sandbox runs the saved tool, the mail API rejects it, the loop reads the error, the model saves a fixed tool to the toolbox, and the sandbox runs it again. Until the email sends.",
    ],
    html: `<div class="kicker">Chapter 11</div><h2>We already have every piece it needs</h2>
      ${Deck.arch({ chapter: 11, states: { 1: { mark: { mail: "bad" } } },
        turn: { at: 2, path: "the self-repair loop: sandbox mail! loop toolbox+ sandbox | until the email sends" } })}`,
  });
  Deck.add({
    id: "ch11-repair", section: "repair", kind: "head c3",
    notes: [
      `A real run from the guide, ${g("break-it")}: chat 2, after the switch is on. The send_email tool was saved in chat 1, before the switch. It sends no User-Agent.`,
      "A new chat, same request as before: email the team the top Hacker News story.",
      "The model writes a program that uses the saved tool. It doesn't know anything changed.",
      "The mail API says no: 400, user_agent_required. And the message says exactly what to add, with an example value.",
      "So the model calls create_tool with the same name. The fix is the header, using the example value from the error. (It also renamed a variable while it was in there.)",
      "create_tool overwrites agent_tools/send_email.baml. If the fix hadn't compiled, saving would fail with line numbers, and it would try again.",
      "Then it retries what you asked, with the fixed tool.",
      "200, sent.",
      `And it tells you what happened. No new loop code made this work: the 400 is just a result in the history, and one line in the prompt says what to do when a saved tool fails. Every later chat gets the fixed tool, because the fix lives in agent_tools/. (${g("how-repair")})`,
    ],
    onStep: scroll,
    html: `${css}<div class="kicker">Chapter 11</div><h2>It reads the error and fixes the tool</h2>
      ${replay("chat 2, switch on", [
        { t: "note", html: "mail API: <code>User-Agent</code> now required" },
        { t: "user", at: 1, html: P11b },
        { t: "step", at: 2, k: "run_code", why: "Fetches the current top Hacker News story and emails it to team@example.com.", code: code("c3-repair-run", { hl: "3" }) },
        { t: "res", cls: "err", at: 3, html: 'runtime error: mail API returned 400: {"error":"user_agent_required","message":"This API now requires a User-Agent header that names your client, for example \\"User-Agent: workshop-agent/1.0\\"."}' },
        { t: "step", cls: "edit", at: 4, k: "create_tool", why: "send_email", f: "agent_tools/send_email.baml",
          code: code("c3-repair-diff", { lineAttrs: { 3: 'data-d="-"', 4: 'data-d="+"' } }) },
        { t: "res", cls: "ok", at: 5, html: "saved send_email(to: string, subject: string, body: string) -&gt; string" },
        { t: "step", at: 6, k: "run_code", why: "Retries sending the current top Hacker News story with the fixed email tool." },
        { t: "res", cls: "ok", at: 7, html: '"Sent: ... 201 points, by wglb ... Mail API: 200 {\\"status\\":\\"sent\\",\\"to\\":\\"team@example.com\\"}"' },
        { t: "reply", at: 8, html: "I emailed team@example.com the current top Hacker News story. The mail API returned <code>200 sent</code>. <mark>The first attempt failed with a 400 because the mail API now requires a <code>User-Agent</code> header. I updated the saved <code>send_email</code> tool to send <code>workshop-agent/1.0</code>, the example name from the error message, and then retried.</mark>" },
      ], "left:140px;top:262px;width:1640px;height:740px")}
      <div class="c3-cap">Figure 1: a real run, from the guide.</div>`,
  });
  Deck.add({
    id: "ch11-run", section: "repair", kind: "head",
    notes: [`Check out the tag and start the server. The mail switch starts off. Guide: ${g("mail-tool")}.`],
    html: `<div class="kicker">Chapter 11</div><h2>Check out, run</h2>
      ${Deck.checkout(11, ["$ baml run main", "[INFO] Listening on http://127.0.0.1:4321"])}`,
  });
  Deck.prompt(11, {
    text: P11a, part: [1, 2],
    look: "It should save <code>send_email</code> and send. The tool sets no <code>User-Agent</code>.",
    notes: [`First, with the switch off: save a mail tool and use it. This is the guide's chat 1, ${g("mail-tool")}. The saved tool sends no User-Agent header, because baml.http doesn't add one unless you ask.`],
  });
  Deck.add({
    id: "ch11-break", section: "repair", kind: "head c3 c3brk",
    notes: [
      `Now break it. In the sidebar, under Mail server, turn on "Require a User-Agent header". Or do it with curl. (${g("break-it")})`,
      "The second curl sends an empty User-Agent, to show the 400 people will get. Then open a new chat for the next prompt.",
    ],
    html: `${css}<style>
        .c3brk .tg{position:absolute;left:140px;top:300px;display:flex;align-items:center;gap:22px;padding:22px 30px;border:2px solid var(--rule);border-radius:16px;background:var(--bg);box-shadow:var(--shadow)}
        .c3brk .tg .lbl{margin-right:14px}
        .c3brk .tg .sw{width:64px;height:36px;border-radius:999px;background:var(--accent);position:relative}
        .c3brk .tg .sw::after{content:"";position:absolute;right:4px;top:4px;width:28px;height:28px;border-radius:50%;background:#fff}
        .c3brk .tg b{font:500 26px/1 var(--sans);color:var(--ink)}
      </style>
      <div class="kicker">Chapter 11</div><h2>Now break it</h2>
      <div class="tg"><span class="lbl">Mail server</span><span class="sw"></span><b>Require a User-Agent header</b></div>
      ${Deck.term("step-11", [
        "$ curl -s -X PUT localhost:4321/mail/settings -d '{\"require_user_agent\": true}'",
        "{\"require_user_agent\":true}",
        [1, "$ curl -s -H 'User-Agent:' -X POST localhost:4321/mail/send -d '{\"to\":\"a\",\"subject\":\"b\",\"body\":\"c\"}'"],
        [1, "{\"error\":\"user_agent_required\",\"message\":\"This API now requires a User-Agent header that names your client, for example \\\"User-Agent: workshop-agent/1.0\\\".\"}"],
      ], { style: "position:absolute;left:140px;top:450px;width:1640px", size: 26 })}`,
  });
  Deck.prompt(11, {
    text: P11b, part: [2, 2],
    look: "In a <b>new</b> chat. It should hit the 400, fix <code>send_email</code>, retry.",
    notes: [`A new chat, so the fix can't come from the old conversation. Watch for the error, a create_tool card with the header, and the retry. Guide: ${g("break-it")}.`],
  });
  Deck.checkpoint(11, "A good error message does most of the work.", [
    "A saved tool is code, so it breaks when an API changes. A clear error message was enough for the agent to fix the tool and retry: ours names the header and gives an example value, and the model used that exact value.",
    `That's rung 3: it keeps its code and edits it. Questions? Guide checkpoint: ${g("how-repair")}.`,
  ]);

  // =====================================================================================
  // Chapter 12: Ask before sending
  // =====================================================================================
  const P12 = "Email team@example.com the current top story on Hacker News.";
  Deck.chapter(12, [
    `It can fix its own email tool now. Which means it can send email on its own, with nobody looking. Guide: ${g("approvals")}.`,
  ]);
  Deck.problem(12, "It emails the whole team. Nobody checked.", [
    "One bad program and the whole team gets spammed. We want: you mark a tool \"ask me first\", and the agent stops before running code that calls it, and shows you the code.",
    `The loop's state is saved and the turn ends. Your next request is the answer: approve and it runs, deny and the model is told nothing ran. (${g("approvals-why")})`,
  ]);
  Deck.add({
    id: "ch12-arch", section: "repair", kind: "head",
    notes: [
      "Before: everything up to saved chats.",
      "After: an approvals box. It's just a list of tool names in .data/approvals.json, and a check on the model's code before it runs.",
      "A paused step: the sandbox is about to run code that calls send_email, approvals says ask first, the step is saved with the chat, the browser shows Approve and Deny, and after you approve, the loop runs the saved code.",
    ],
    html: `<div class="kicker">Chapter 12</div><h2>Pause, save, resume</h2>${Deck.arch({ chapter: 12, build: 1, turn: 2 })}`,
  });
  Deck.add({
    id: "ch12-seq", section: "repair", kind: "head c3",
    notes: [
      `The guide's sequence diagram, approve case, ${g("approvals-how")}. Five parties: you, the server, the agent loop, the approvals list, and the chat's file.`,
      "Request one: you ask for an email. The server loads the conversation from its file.",
      "It runs the loop. The model writes code that calls tools.send_email.",
      "Before running it: does this code call a tool marked \"ask me first\", directly or through another tool? It reads the source. send_email is marked.",
      "The loop stops before running anything and returns the step it paused on. The server writes it into the chat's JSON file, right next to the history.",
      "The browser shows the code with Approve and Deny, and the request ends. Nothing is waiting in memory: the server can even restart here.",
      "Request two: your answer. The paused step comes back from the file.",
      "resolve_approval runs the exact code you saw, and records the result in the history. Then the loop carries on, as if it never stopped.",
      "The model sees the result and replies. One email sent, with your OK. Deny takes the other branch: the result says nothing ran, and the model doesn't try another way.",
    ],
    onStep: scroll,
    html: `${css}<div class="kicker">Chapter 12</div><h2>Two requests. A restart in between? Fine.</h2>
      ${seq({
        id: 12,
        lanes: [["you", "browser"], ["server", "respond"], ["agent loop", "run_agent"], ["approvals", "approvals.json"], ["chat file", "chats/&lt;id&gt;.json"]],
        rows: [
          [0, 1, "go", "<code>POST { message: \"Email team@...\" }</code>", 1],
          [1, 4, "go", "load chat", 1],
          [1, 2, "go", "<code>run_agent(chat.turns)</code>", 2],
          [2, 2, "self", "model: run_code calling <code>tools.send_email</code>", 2],
          [2, 3, "go", "<code>needs_approval(code)</code>", 3],
          [3, 2, "back", "<code>send_email: ask me first</code>", 3],
          [2, 1, "back", "<code>PendingApproval { id, code, tools }</code>", 4],
          [1, 4, "go", "save <code>chat.pending</code>", 4],
          [1, 0, "back", "approval card", 5],
          ["band", "the request is over; the server can even restart", 5],
          [0, 1, "go", "<code>POST { message: \"\", approval: \"approve\" }</code>", 6],
          [1, 4, "go", "load chat: <code>pending</code> is there", 6],
          [1, 1, "self", "run the saved code: <code>200 sent</code>", 7],
          [1, 2, "go", "<code>run_agent(chat.turns)</code>", 7],
          [2, 1, "back", "reply", 8],
          [1, 0, "back", "\"I emailed team@example.com the top story.\"", 8],
        ],
      })}`,
  });
  Deck.add({
    id: "ch12-run", section: "repair", kind: "head",
    notes: [`Check out and run. Then tick the box on send_email in the Tools panel. The curl does the same thing: approvals are a list of tool names in .data/approvals.json. Guide: ${g("approvals-how")}.`],
    html: `<div class="kicker">Chapter 12</div><h2>Check out, run</h2>
      ${Deck.checkout(12, ["$ baml run main", "[INFO] Listening on http://127.0.0.1:4321",
        "# in another terminal, or tick the box in the Tools panel:",
        "$ curl -s -X PUT localhost:4321/api/tools/send_email/approval -d '{\"required\": true}'",
        "# returns the tool list, with needs_approval: true on send_email"], { size: 26 })}`,
  });
  Deck.prompt(12, {
    text: P12,
    look: "Tick <b>Ask me before it runs</b> on <code>send_email</code> first. Then approve, or deny.",
    notes: [`Tick the box first, then send this. Try both answers. For the deny, restart the server before you click it: the paused step waits in the chat's file. Guide: ${g("approvals-why")}.`],
  });
  Deck.add({
    id: "ch12-card", section: "repair", kind: "head c3 c3ask",
    notes: [
      "What you should see. It fetches the story first: that code calls no gated tool, so it runs. The send is a separate step, and it stops with the code and two buttons.",
      "Approve: the saved code runs, 200 sent, and it replies.",
      "Deny: the result says nothing ran. The model doesn't try another way; it shows you the draft and asks how to go on. Both from real runs; the deny came after a server restart.",
    ],
    html: `${css}<style>
        .c3ask .c3-rp{display:block}
        .c3ask .c3-track{gap:12px}
        .c3ask .c3-t{font-size:22px}
        .c3ask .btns{display:flex;gap:10px;padding:0 18px 14px}
        .c3ask .btns span{font:500 18px/1 var(--sans);padding:9px 18px;border-radius:999px;border:1.6px solid var(--node);background:var(--bg);color:var(--body);transition:background .3s,border-color .3s,color .3s}
        .c3ask .btns span.on{background:var(--ink);border-color:var(--ink);color:#fff}
        .c3ask .br{display:grid}
        .c3ask .br>div{grid-area:1/1;display:flex;flex-direction:column;gap:12px}
        .c3ask .tools{position:absolute;left:1220px;top:262px;width:560px}
        .c3ask .tools .lbl{display:block;margin:6px 0 16px}
        .c3ask .tool{border:2px solid var(--node);border-radius:14px;background:var(--bg);box-shadow:var(--shadow);padding:14px 18px;margin-bottom:14px;font-size:20px;line-height:1.4}
        .c3ask .tool b{display:block;font:500 21px/1.3 var(--mono);color:var(--ink);margin-bottom:4px}
        .c3ask .tool small{font-size:19px;color:var(--muted)}
        .c3ask .tool .o{float:right;font:500 15px/24px var(--sans);color:var(--muted);background:var(--raised);border-radius:999px;padding:0 12px}
        .c3ask .tool.new{border-color:var(--lime-b);background:var(--lime)}
        .c3ask .tool.new b,.c3ask .tool.new small{color:var(--lime-t)}
        .c3ask .tool.new .o{background:var(--bg);color:var(--lime-t)}
        .c3ask .askbox{display:flex;align-items:center;gap:10px;margin-top:10px;font:500 19px/1 var(--sans);color:var(--yellow-t)}
        .c3ask .askbox i{width:22px;height:22px;border-radius:5px;background:var(--yellow-t);position:relative}
        .c3ask .askbox i::after{content:"";position:absolute;left:7px;top:3px;width:6px;height:11px;border:solid #fff;border-width:0 3px 3px 0;transform:rotate(45deg)}
      </style>
      <div class="kicker">Chapter 12</div><h2>Approve, or deny?</h2>
      <div class="c3-rp replay" style="left:140px;top:262px;width:1040px;height:720px">
        <div class="c3-track">
          <div class="c3-t user">${P12}</div>
          <div class="c3-t step"><div class="h"><span class="k">run_code</span><span>Fetch the current top Hacker News story.</span><span class="f" style="color:var(--ok)">done</span></div></div>
          <div class="c3-t step ask"><div class="h"><span class="k">needs approval</span><span>Send the top story to team@example.com.</span><span class="f">calls tools.send_email</span></div>
            ${code("c3-approve-run")}
            <div class="btns" style="margin-top:12px"><span data-on="1-1:on">Approve</span><span data-on="2:on">Deny</span></div></div>
          <div class="br">
            <div data-at="1" data-until="1">
              <div class="c3-t step"><div class="h"><span class="k">run_code</span><span>Send the top story to team@example.com.</span></div></div>
              <div class="c3-t res ok">"200 {\\"status\\":\\"sent\\",\\"to\\":\\"team@example.com\\"}"</div>
              <div class="c3-t reply">I emailed team@example.com the current top Hacker News story, and the mail API reported it as sent.</div>
            </div>
            <div data-at="2">
              <div class="c3-t res err" style="margin-top:0">the user denied this run, which calls tools.send_email. Nothing ran.</div>
              <div class="c3-t reply">The email to team@example.com <b>was not sent</b>, because you denied the run. This is the draft I would have sent: ... How would you like to go on? I can change the wording or recipient, or leave it unsent.</div>
            </div>
          </div>
        </div>
      </div>
      <div class="tools replay">
        <span class="lbl">Tools</span>
        <div class="tool"><span class="o">built-in</span><b>http_request(url, ...)</b><small>Sends an HTTP request and returns the status code and body.</small></div>
        <div class="tool new"><span class="o">agent</span><b>send_email(to, subject, body)</b><small>Sends an email through the mail API.</small><span class="askbox"><i></i>Ask me before it runs</span></div>
      </div>
      ${Deck.promptCorner(P12, { style: "right:140px;bottom:64px" })}`,
  });
  Deck.checkpoint(12, "An approval is just a pause. Save, end, resume.", [
    "Pausing is just saving, which we already do since chapter 10. The paused step goes in the chat's file, and the next request picks it up. Send a new message instead of answering and the step counts as denied, so a chat never gets stuck.",
    `This is a guardrail we keep strict: the model can't edit the approvals list. One caution from the guide: reading the source misses a tool name built at run time and called with reflect.call_any, so for real users, enforce approvals where the tool runs too. Questions? (${g("approvals-how")})`,
  ]);

  // =====================================================================================
  // Chapter 13: Keep keys secret
  // =====================================================================================
  const P13a = 'Can we add a tool to search the Exa API? Then search it for "BAML agent workshop" and give me the top 3.';
  const P13b = 'Search Exa for "BAML language" and give me the top result.';
  Deck.chapter(13, [`Let's give the agent a web search, with Exa. Exa needs an API key. Guide: ${g("secrets")}.`]);
  Deck.problem(13, "Paste a key, and it's in every trace.", [
    "The easy thing is to paste the key into the chat. But then it's in the history: it goes to the model on every step, into every trace in Boundary Cloud, and into the chat's file.",
    `What we want: the code asks for a key by name, host.secret("EXA_API_KEY"). If it isn't saved yet, the loop pauses, like an approval, and the UI shows a password box. The value lives in .data/secrets.json. (${g("secrets-why")})`,
  ]);
  Deck.add({
    id: "ch13-arch", section: "repair", kind: "head",
    notes: [
      "Before: approvals are in.",
      "After: a secrets box. Names go to the model; values stay on disk, in .data/secrets.json.",
      "The key's path: from the password box in the browser, to the secrets file, to the sandbox, where the running program puts it in an HTTP header. Never through the model.",
    ],
    html: `<div class="kicker">Chapter 13</div><h2>The model gets the name. Never the key.</h2>${Deck.arch({ chapter: 13, build: 1, turn: 2 })}`,
  });
  Deck.add({
    id: "ch13-seq", section: "repair", kind: "head c3",
    notes: [
      `The guide's sequence diagram, first-time case, ${g("secrets-how")}. Same shape as approvals, with a secrets lane. Watch the yellow: that's where the value goes.`,
      "You ask for something that needs Exa. The model writes code that calls tools.exa_search, and inside that tool: host.secret(\"EXA_API_KEY\").",
      "Before running it, look for secret(\"...\") in the code and in every tool it calls, and check which names are saved. No key yet.",
      "So pause, exactly like an approval: nothing has run, the step is saved with the chat. The browser shows the code and a password box. Only the name came from the server.",
      "You paste the key. It goes straight to the server, never into the chat, and it's saved in .data/secrets.json, readable only by you.",
      "Then the card resumes the paused step, like Approve. resolve_approval checks the step again before running it: approvals first, then secrets. Now it's there.",
      "The saved code runs. Inside the tool, host.secret reads the value from the file. The value only exists inside the running program.",
      "It goes to Exa in a header. Before run_code returns, every saved value in the result or the error is replaced with [secret:EXA_API_KEY]. The trace gets the redacted copy too.",
      "The result is recorded in the history. It never had the key in it. The loop carries on.",
      "The model sees the results and replies. It only ever handled the name.",
    ],
    onStep: scroll,
    html: `${css}<div class="kicker">Chapter 13</div><h2>Same pause as approvals</h2>
      ${seq({
        id: 13,
        lanes: [["you", "browser"], ["server", "respond"], ["agent loop", "run_agent"], ["sandbox", "run_code"], ["secrets", "secrets.json"]],
        rows: [
          [0, 1, "go", "<code>POST { message: \"Search Exa for ...\" }</code>", 1],
          [1, 2, "go", "<code>run_agent(chat.turns)</code>", 1],
          [2, 2, "self", "model: run_code calling <code>tools.exa_search</code>", 1],
          [2, 4, "go", "<code>missing_secrets(code)</code>", 2],
          [4, 2, "back", "<code>EXA_API_KEY: not set</code>", 2],
          [2, 1, "back", "<code>PendingApproval { secrets: [\"EXA_API_KEY\"] }</code>", 3],
          [1, 0, "back", "a password box", 3],
          ["band", "the request is over", 3],
          [0, 1, "go val", "<code>PUT /api/secrets/EXA_API_KEY { value }</code>", 4],
          [1, 4, "go val", "write, <code>chmod 600</code>", 4],
          [0, 1, "go", "<code>POST { message: \"\", approval: \"approve\" }</code>", 5],
          [1, 4, "go", "<code>gate(step)</code> again", 5],
          [4, 1, "back", "<code>EXA_API_KEY: saved</code>", 5],
          [1, 3, "go", "<code>run_code(code)</code>", 6],
          [3, 4, "go", "<code>host.secret(\"EXA_API_KEY\")</code>", 6],
          [4, 3, "back val", "<code>the value</code>", 6],
          [3, 3, "self val", "<code>POST api.exa.ai  x-api-key: ...</code>", 7],
          [3, 3, "self", "<code>redact(result)</code>", 7],
          [3, 1, "back", "3 results", 8],
          [1, 2, "go", "<code>run_agent(chat.turns)</code>", 8],
          [2, 1, "back", "reply", 9],
          [1, 0, "back", "\"Here are the top 3 ...\"", 9],
        ],
      })}`,
  });
  Deck.add({
    id: "ch13-run", section: "repair", kind: "head",
    notes: [`Get a free API key at exa.ai first. Then check out and run. Guide: ${g("secrets-try")}.`],
    html: `<div class="kicker">Chapter 13</div><h2>Check out, run</h2>
      ${Deck.checkout(13, ["# get a free API key at exa.ai", "$ baml run main", "[INFO] Listening on http://127.0.0.1:4321"])}`,
  });
  Deck.prompt(13, {
    text: P13a, part: [1, 2],
    look: "A card asks for <code>EXA_API_KEY</code>. Paste it, <b>Save and continue</b>.",
    notes: [
      `The guide's real run, ${g("secrets-why")}: the agent writes exa_search with host.secret("EXA_API_KEY"), then pauses for the key. It never asks you to paste the key into the chat. After it runs, open the Secrets tab (the name, never the value) and look in .data/chats/: the key isn't there either.`,
    ],
  });
  Deck.prompt(13, {
    text: P13b, part: [2, 2],
    look: "First <b>Replace</b> the key with a wrong one. It should ask again.",
    notes: [
      `In the Secrets tab, click Replace and save a wrong value. Then ask for another search. Exa answers 401; the agent reads it and calls host.request_secret("EXA_API_KEY"), so the card says "The saved value didn't work. Enter a new one". Guide: ${g("secrets-replace")}.`,
    ],
  });
  Deck.checkpoint(13, "A secret is a name. The value stays on disk.", [
    "A missing secret is a pause, the same as an approval. So is a wrong one, when the agent calls request_secret. And redact on the way out, in the function the trace records.",
    `Is it safe? Safer, not safe. The model's code still runs in our process, so code that wanted to could read .data/secrets.json. Same pretend sandbox as section 2.5. Questions? (${g("secrets-how")})`,
  ]);

  // =====================================================================================
  // Chapter 14: Remember how you like it
  // =====================================================================================
  const P14a = "From now on, please talk to me concisely. No fluff.";
  const P14b = "Compare pikachu and charizard";
  Deck.chapter(14, [`Sometimes you want the agent to remember something about you. Guide: ${g("memory")}.`]);
  Deck.problem(14, "New chat, and it forgets you.", [
    "\"Please talk to me concisely.\" \"Text me like gen alpha.\" The agent forgets all of that the moment you open a new chat, because the history only lives in one conversation.",
    `So we give it a MEMORY.md file it can rewrite as you talk. (${g("memory-why")})`,
  ]);
  Deck.add({
    id: "ch14-arch", section: "repair", kind: "head",
    notes: [
      "Before: secrets are in.",
      "After: memory. It's a file, MEMORY.md, in the project folder. And the model already knows how to edit text.",
      "On every step, not once per chat, the loop reads MEMORY.md and puts it in the prompt.",
      "And there's one new action, update_memory, that carries the whole new file. The loop writes it, so the very next step already has it.",
    ],
    html: `<div class="kicker">Chapter 14</div><h2>One file, in every prompt</h2>
      ${Deck.arch({ chapter: 14, build: 1, turns: [
        { at: 2, path: "every step: memory loop model | MEMORY.md in the prompt" },
        { at: 3, path: "update_memory: model loop memory+ | the whole file, rewritten" },
      ] })}`,
  });
  // the memory picture: one chat at a time on the left, MEMORY.md on the right
  const chats = [
    { n: 1, at: 1, until: 1, items: [
      { t: "user", html: P14a },
      { t: "step", cls: "mem", k: "update_memory", why: "User wants concise replies.", f: "MEMORY.md", delay: 500 },
      { t: "reply", html: "Got it. I'll keep it short.", delay: 1100 },
    ] },
    { n: 2, at: 2, until: 2, items: [
      { t: "user", html: "new rule: text me like a gen alpha kid would. still keep it short" },
      { t: "step", cls: "mem", k: "update_memory", why: "User wants Gen Alpha texting style, still short.", f: "MEMORY.md", delay: 500 },
      { t: "reply", html: "bet, got u &#x1FAE1; gen alpha mode on, short n sweet fr. wsg?", delay: 1100 },
    ] },
    { n: 3, at: 3, items: [
      { t: "user", html: P14b },
      { t: "step", k: "run_code", why: "Fetch Pikachu and Charizard data from PokeAPI to compare them.", delay: 500 },
      { t: "reply", html: "<b>pikachu vs charizard</b> &#x26A1;&#x1F525; ... zard clears fr, wins every stat &#x1F480; pika's one W: electric hits flying for 2x, so it's not totally cooked. still lowkey the underdog no cap", delay: 1100 },
      { t: "user", at: 4, html: "ok that's a bit much. drop the gen alpha thing, but be a little bubbly instead" },
      { t: "step", at: 4, cls: "mem", k: "update_memory", why: "Swapped Gen Alpha style for a slightly bubbly tone.", f: "MEMORY.md", delay: 500 },
      { t: "reply", at: 4, html: "Got it, saved! &#x2728; No more slang, just short and cheerful. Charizard still wins that matchup, though Pikachu has a super-effective zap up its sleeve! &#x26A1; What's next? &#x1F60A;", delay: 1100 },
    ] },
  ];
  Deck.add({
    id: "ch14-memory", section: "repair", kind: "head c3 c3mem",
    notes: [
      `Real runs from the guide, ${g("memory-why")}: four turns across three chats. MEMORY.md starts empty.`,
      "Chat 1: \"From now on, please talk to me concisely.\" The model picks update_memory, and the file gets one bullet.",
      "Chat 2, a new conversation, a new rule on top. The model writes the whole file again with a second bullet, and replies in the new style straight away, because the file is read on every step.",
      "Chat 3 has never heard any of this. But both bullets are in its prompt, so the Pokémon comparison comes back in gen alpha. (The reply's table is left out here.)",
      "\"That's a bit much.\" It rewrites the file: drops the gen alpha rule, adds bubbly. Rewriting the whole file, instead of appending, is what lets it drop a rule you take back. The memory never mentions Pokémon: it's only about how to talk.",
    ],
    onStep: scroll,
    html: `${css}<style>
        .c3mem .c3-rp{left:140px;top:262px;width:1000px;height:740px}
        .c3mem .tabs{position:absolute;right:22px;top:11px;display:flex;gap:10px}
        .c3mem .tabs .chip{font-size:18px;padding:8px 16px;transition:background .3s,border-color .3s,color .3s}
        .c3mem .tabs .chip.cur{background:var(--bg);border-color:var(--accent);color:var(--accent)}
        .c3mem .c3-bar{position:relative}
        .c3mem .layer{position:absolute;inset:0}
        .c3mem .layer .c3-vp{position:absolute;inset:0}
        .c3mem .file{position:absolute;left:1180px;top:262px;width:600px;border:2px solid var(--rule);border-radius:16px;background:var(--bg);box-shadow:var(--shadow)}
        .c3mem .file .fh{display:flex;align-items:baseline;gap:14px;padding:18px 24px;border-bottom:1.6px solid var(--rule)}
        .c3mem .file .fh b{font:500 24px/1 var(--mono);color:var(--ink)}
        .c3mem .file .fh small{font:400 18px/1 var(--sans);color:var(--faint)}
        .c3mem .file .fb{position:relative;padding:18px 24px 26px;display:flex;flex-direction:column;gap:10px;min-height:260px}
        .c3mem .fl{font:400 22px/1.45 var(--mono);color:var(--body);padding:6px 12px;border-radius:8px;border:1.6px solid transparent;transition:background .4s,border-color .4s,color .4s,opacity .45s var(--ease),transform .45s var(--ease)}
        .c3mem .fl.empty{position:absolute;color:var(--faint)}
        .c3mem .fl.new{background:var(--lime);border-color:var(--lime-b);color:var(--lime-t)}
        .c3mem .fl.read{background:var(--accent-soft);border-color:var(--accent-b);color:var(--accent)}
        .c3mem .fl.del{background:#FDECEA;color:var(--bad);text-decoration:line-through}
        .c3mem .fnote{position:absolute;left:1180px;top:640px;width:600px;font:400 20px/1.4 var(--sans);color:var(--faint)}
      </style>
      <div class="kicker">Chapter 14</div><h2>New chat. Same rules.</h2>
      <div class="c3-rp replay">
        <div class="c3-bar"><span class="dot"></span>three chats
          <span class="tabs">${chats.map((c) => `<span class="chip" data-on="${c.at}-${c.until ?? 9}:cur">chat ${c.n}</span>`).join("")}</span></div>
        <div style="position:relative;flex:1">
          ${chats.map((c) => `<div class="layer" data-at="${c.at}" ${c.until !== undefined ? `data-until="${c.until}"` : ""} data-anim="fade">
            <div class="c3-vp"><div class="c3-track">${c.items.map((m) => item({ ...m, at: m.at ?? c.at })).join("")}</div></div></div>`).join("")}
        </div>
      </div>
      <div class="file replay">
        <div class="fh"><b>MEMORY.md</b><small>project folder</small></div>
        <div class="fb">
          <div class="fl empty" data-until="0">(empty)</div>
          <div class="fl" data-at="1" style="transition-delay:700ms" data-on="1-1:new 3-3:read">- Talk concisely. No fluff.</div>
          <div class="fl" data-at="2" style="transition-delay:700ms" data-on="2-2:new 3-3:read 4:del">- Text like a Gen Alpha kid would (slang, casual), still short.</div>
          <div class="fl" data-at="4" style="transition-delay:700ms" data-on="4:new">- Be a little bubbly (no Gen Alpha slang).</div>
        </div>
      </div>
      <div class="fnote" data-at="3">Read on every step.</div>`,
  });
  Deck.add({
    id: "ch14-run", section: "repair", kind: "head",
    notes: [`Check out and run, then open the Memory tab in the right-hand panel. MEMORY.md is a plain file in the project folder, so you can edit it by hand too. Guide: ${g("memory-try")}.`],
    html: `<div class="kicker">Chapter 14</div><h2>Check out, run</h2>
      ${Deck.checkout(14, ["$ baml run main", "[INFO] Listening on http://127.0.0.1:4321", "# open the Memory tab in the right-hand panel"])}`,
  });
  Deck.prompt(14, {
    text: P14a, part: [1, 2],
    look: "A card shows the change to <code>MEMORY.md</code>, and the tab updates.",
    notes: [`Tell it how you'd like to be talked to. This one, or your own: "text me like gen alpha", "be bubbly". Guide: ${g("memory-try")}.`],
  });
  Deck.prompt(14, {
    text: P14b, part: [2, 2],
    look: "In a <b>new</b> chat. Then take a rule back: \"forget the ...\"",
    notes: [`A fresh chat that has never heard your rule. The reply should follow MEMORY.md. Then take a rule back and watch it disappear from the file. Guide: ${g("memory-try")}.`],
  });
  Deck.checkpoint(14, "Memory is a text file it rewrites.", [
    "Memory is just a file, and the model already knows how to edit text. One new action, and the file in every prompt. Rewriting the whole file means old rules get cleaned up instead of piling up.",
    `Anything in MEMORY.md goes into every prompt, so keep it short. Rung 3 again: it edits its own context. Questions? (${g("memory-how")})`,
  ]);

  // =====================================================================================
  // Chapter 15: Track users
  // =====================================================================================
  Deck.chapter(15, [`Last chapter. The dashboard counts chats, turns and code runs. Guide: ${g("users")}.`]);
  Deck.problem(15, "Forty turns. One person, or forty?", [
    "The dashboard can't tell people apart. Forty turns could be one person stuck in a loop, or forty people who each asked once. We can't see who gets something out of it, how far people get, or who comes back.",
    `The fix is already in the tracing API: the trace context. In chapter 6 we used it to label each turn with its chat. Now it says who sent the turn. (${g("users-why")})`,
  ]);
  Deck.add({
    id: "ch15-arch", section: "repair", kind: "head",
    notes: [
      "Before: everything but user tags.",
      "After: user tags. trace.context with a distinct_id, who, and metadata, tags. It's a few lines in chat.baml.",
      "One turn: the browser sends who it is, the server makes a trace context, and every span the loop records under it carries the user and the tags, all the way to Boundary Cloud. Including the HTTP requests from the model's own program.",
    ],
    html: `<div class="kicker">Chapter 15</div><h2>Tag every turn with a user</h2>
      ${Deck.arch({ chapter: 15, build: 1, turn: { at: 2, path: "a turn: browser server users loop cloud | who sent it, on every span" } })}`,
  });
  const ctxRows = [
    [0, "user.run_agent"], [1, "user.NextStep"], [1, "user.run_code"],
    [2, "GET /v0/topstories.json", "http"], [2, "GET /v0/item/50805617.json", "http"], [1, "user.NextStep"],
  ];
  const fnl = [["Asked something", 3, 100], ["Agent ran code", 2, 66.7], ["Sent an email", 2, 66.7], ["Started a 2nd chat", 1, 33.3]];
  Deck.add({
    id: "ch15-users", section: "repair", kind: "head c3 c3usr",
    notes: [
      `Two pictures from the guide's real run, ${g("users-tag")}. The code change: distinct_id is the user now, and the chat becomes a tag, next to the turn number and the message.`,
      "Here's one of ben's turns, read back with baml query. Every span under the turn carries the same user, in blue, and tags, in grey. Including the two GETs to the Hacker News API, from the program the model wrote.",
      `So now you can count users step by step. Our funnel: asked something, the agent ran code, an email went out, came back for a second chat. Three users: cleo only said hi, ana and ben both ran code and sent email, and only ana came back. (${g("users-funnel")})`,
    ],
    html: `${css}<style>
        .c3usr .pn{position:absolute;top:262px;height:500px;background:var(--panel);border-radius:20px;padding:28px 32px}
        .c3usr .pn>.lbl{display:block;margin-bottom:24px}
        .c3usr .ctx{display:grid;gap:14px;font:400 21px/1.3 var(--mono)}
        .c3usr .ctx-row{display:flex;align-items:center;gap:10px;padding-left:calc(var(--d) * 44px)}
        .c3usr .ctx-row .n{background:var(--bg);border:2px solid var(--node);border-radius:10px;padding:8px 14px;color:var(--ink);margin-right:6px;white-space:nowrap}
        .c3usr .ctx-row .n.http{color:var(--muted)}
        .c3usr .tagp{font:500 17px/28px var(--mono);padding:0 12px;border-radius:999px;border:1.6px solid var(--rule);background:var(--raised);color:var(--muted);white-space:nowrap}
        .c3usr .tagp.u{border-color:var(--blue-b);background:var(--blue);color:var(--blue-t)}
        .c3usr .fnl{display:grid;gap:30px;margin-top:20px}
        .c3usr .fnl-row{display:grid;grid-template-columns:230px minmax(0,1fr) 120px;gap:18px;align-items:center;font:400 22px/1.3 var(--sans);color:var(--ink)}
        .c3usr .fnl-track{position:relative;height:44px;border-left:1.6px solid var(--rule)}
        .c3usr .fnl-bar{position:absolute;top:3px;bottom:3px;left:0;width:0;border-radius:8px;border:2px solid var(--node);background:var(--bg);transition:width .8s cubic-bezier(.22,1,.36,1)}
        .c3usr .fnl-bar.first{border-color:var(--blue-b);background:var(--blue)}
        .c3usr .fnl-bar.go{width:var(--w)}
        .c3usr .pct{text-align:right;color:var(--muted);font-variant-numeric:tabular-nums}
        .c3usr .pct b{color:var(--ink);font-weight:500;font-size:30px;margin-right:8px}
      </style>
      <div class="kicker">Chapter 15</div><h2>Every span knows who</h2>
      <div class="pn replay" style="left:140px;width:860px">
        <span class="lbl">one of ben's turns</span>
        <div class="ctx">${ctxRows.map(([d, n, c], i) => `<div class="ctx-row" style="--d:${d};transition-delay:${i * 160}ms" data-at="1">
          <span class="n ${c || ""}">${n}</span><span class="tagp u">ben</span><span class="tagp">chat ben-1</span><span class="tagp">turn 1</span></div>`).join("")}</div>
      </div>
      <div class="pn replay" style="left:1040px;width:740px" data-at="2">
        <span class="lbl">Funnel · 3 users</span>
        <div class="fnl">${fnl.map(([l, v, w], i) => `<div class="fnl-row"><span>${l}</span>
          <div class="fnl-track"><i class="fnl-bar ${i ? "" : "first"}" style="--w:${w}%;transition-delay:${300 + i * 350}ms" data-on="2:go"></i></div>
          <span class="pct"><b>${v}</b>${Math.round(w)}%</span></div>`).join("")}</div>
      </div>
      <div class="c3-cap" style="top:790px;bottom:auto">Figure 1: one real run, from the guide.</div>`,
  });
  Deck.add({
    id: "ch15-run", section: "repair", kind: "head c3 c3tabs",
    notes: [
      `Check out and run. Then open two tabs, one per user: ?user= picks a name for that tab only, so two tabs can play two users. Without it the browser keeps an id in localStorage. Guide: ${g("users-try")}.`,
    ],
    html: `<style>
        .c3tabs .tabs2{position:absolute;left:140px;top:600px;width:1640px;display:grid;grid-template-columns:1fr 1fr;gap:28px}
        .c3tabs .tb{border:2px solid var(--rule);border-radius:16px;background:var(--panel);padding:16px 18px}
        .c3tabs .tb .url{display:flex;align-items:center;gap:14px;background:var(--bg);border:1.6px solid var(--rule);border-radius:999px;padding:12px 22px;font:400 26px/1 var(--mono);color:var(--body);text-decoration:none}
        .c3tabs .tb .url .u{margin-left:auto;font:500 20px/1 var(--mono);padding:6px 14px;border-radius:999px;background:var(--blue);color:var(--blue-t);border:1.6px solid var(--blue-b)}
      </style>
      <div class="kicker">Chapter 15</div><h2>Check out, run, open two tabs</h2>
      ${Deck.checkout(15, ["$ baml run main", "[INFO] Listening on http://127.0.0.1:4321"])}
      <div class="tabs2 mono" data-at="1">
        <div class="tb"><a class="url" href="http://127.0.0.1:4321/?user=ana" target="_blank">127.0.0.1:4321/?user=ana<span class="u">ana</span></a></div>
        <div class="tb"><a class="url" href="http://127.0.0.1:4321/?user=ben" target="_blank">127.0.0.1:4321/?user=ben<span class="u">ben</span></a></div>
      </div>`,
  });
  Deck.prompt(15, {
    text: P11b,
    look: "As ana. Then a second chat as ben. Then open <code>/dashboard</code>.",
    notes: [
      `Chat as both: one of them sends an email, the other starts a second chat. Then open /dashboard: the Users tile, the Funnel, and the Users table. Click a user. Extra credit: add a tag of your own, like "plan": "free", and group the funnel by it. Guide: ${g("users-try")}.`,
    ],
  });
  Deck.checkpoint(15, "distinct_id is who. metadata is tags.", [
    "Both reach every span under the call. Patches nest: inner tags add to outer ones, and null removes one. Group by the user for per-user numbers, and count users step by step for a funnel.",
    `One note: the context goes to Boundary Cloud with every span. Use an opaque id, not an email address, and keep secrets and personal data out of tags. Questions? (${g("users-query")})`,
  ]);

  // =====================================================================================
  // Chapter 16: Summary, and the close
  // =====================================================================================
  Deck.chapter(16, [`That's all fifteen steps. Let's look at what we built. Guide: ${g("summary")}.`]);
  const strict = { approvals: "wait", secrets: "wait", cloud: "wait", users: "wait" };
  Deck.add({
    id: "ch16-arch", section: "qa", kind: "head c3",
    notes: [
      `One BAML program. It starts with one HTTP tool, writes code to answer questions, keeps the code worth keeping as tools, looks up what it can call, fixes its tools when they break, asks before it does anything risky, uses API keys without ever seeing them, remembers how you like to be talked to, and knows who it's talking to. All of it runs in one baml run main. (${g("architecture")})`,
      "And in yellow, the parts the model can't touch: approvals, secrets, traces, user tags. Plus the timeout around every program, from chapter 5, inside the sandbox.",
    ],
    html: `<style>.c3 .leg{position:absolute;right:140px;top:170px}.c3 .leg .chip{background:var(--yellow);border-color:var(--yellow-b);color:var(--yellow-t)}</style>
      <div class="kicker">Chapter 16</div><h2>One program, strict guardrails</h2>
      <div class="leg" data-at="1"><span class="chip">stays in our code</span></div>
      ${Deck.arch({ upto: 15, tags: "chapter", states: { 1: { mark: strict } } })}`,
  });
  Deck.add({
    id: "ch16-ladder", section: "qa", kind: "head c3 c3lad",
    notes: [
      "Back to the ladder from the talk. How far up did we get?",
      "Rung 1, chapters 3 and 4: it picks one tool per turn. That's tool calling.",
      "Rung 2, chapter 5 and on: it writes the whole program. Code mode.",
      "Rung 3, chapters 7, 11 and 14: it keeps its code as tools, repairs them when they break, and rewrites its own memory.",
      "Rung 4 is Freehand: the agent decides almost everything — and Prime Agent takes rung 3 further by rewriting its own harness. Both need the same strict guardrails we built today. We stopped at rung 3 on purpose.",
    ],
    html: `<style>.c3lad .ladder{gap:12px}.c3lad .rch{position:absolute;left:1290px}</style>
      <div class="kicker">Chapter 16</div><h2>We climbed rungs 1 to 3</h2>
      ${[[4, 328, "not today"], [3, 453, "ch. 7, 11, 14"], [2, 579, "ch. 5, 8"], [1, 705, "ch. 3, 4"]]
        .map(([r, y, t]) => `<span class="chip rch" style="top:${y}px" data-at="${r === 4 ? 4 : r}">${t}</span>`).join("")}
      ${Deck.ladder({ style: "left:140px;top:290px;width:1100px",
        attrs: { 1: 'data-on="1:done"', 2: 'data-on="2:done"', 3: 'data-on="3:done"', 4: 'data-on="0-3:dim 4:cur"' } })}`,
  });
  Deck.add({
    id: "ch16-close", section: "qa", kind: "head c3 c3cl",
    notes: [
      "So here's the whole afternoon in one slide.",
      "The agent writes code: rung 2. It keeps that code as tools and repairs them: rung 3. And it edits its own memory.",
      "And these stay in our code, where the model can't change them: approvals, secrets, timeouts and traces. That's the talk's point again: limit what it can do, not how it does it.",
    ],
    html: `<style>
        .c3cl .cols{position:absolute;left:140px;right:140px;top:330px;display:grid;grid-template-columns:1fr 1fr;gap:40px}
        .c3cl .col{background:var(--panel);border-radius:20px;padding:30px 34px;display:flex;flex-direction:column;gap:16px}
        .c3cl .col>.lbl{margin-bottom:6px}
        .c3cl .it{border:2.4px solid var(--node);border-radius:16px;background:var(--bg);padding:18px 24px;display:flex;align-items:baseline;justify-content:space-between;gap:20px}
        .c3cl .it b{font:500 32px/1.2 var(--sans);color:var(--ink)}
        .c3cl .it small{font:400 20px/1 var(--mono);color:var(--muted);white-space:nowrap}
        .c3cl .it.new{background:var(--lime);border-color:var(--lime-b)}.c3cl .it.new b,.c3cl .it.new small{color:var(--lime-t)}
        .c3cl .it.wait{background:var(--yellow);border-color:var(--yellow-b)}.c3cl .it.wait b,.c3cl .it.wait small{color:var(--yellow-t)}
      </style>
      <div class="kicker">Chapter 16</div><h2>It writes the code. We keep the guardrails.</h2>
      <div class="cols mono">
        <div class="col" data-at="1"><span class="lbl">The agent</span>
          <div class="it new"><b>writes code</b><small>rung 2 · ch. 5</small></div>
          <div class="it new"><b>keeps and repairs it</b><small>rung 3 · ch. 7, 11</small></div>
          <div class="it new"><b>edits its own memory</b><small>ch. 14</small></div>
        </div>
        <div class="col" data-at="2"><span class="lbl">Our code</span>
          <div class="it wait"><b>approvals</b><small>ch. 12</small></div>
          <div class="it wait"><b>secrets</b><small>ch. 13</small></div>
          <div class="it wait"><b>timeouts</b><small>ch. 5</small></div>
          <div class="it wait"><b>traces</b><small>ch. 6, 15</small></div>
        </div>
      </div>`,
  });

  // ---- Q&A: styled like the opening slide, with the sign-up QR
  Deck.add({
    id: "qa",
    section: "qa",
    kind: "c3qa",
    notes: [
      "Thank you. Questions? The guide stays up, and every step is a git tag, so you can finish at home. If you haven't signed up for Boundary Cloud yet, the code's still here.",
    ],
    html: `
      <style>
        .c3qa .o-left{position:absolute;left:140px;top:0;bottom:0;width:980px;display:flex;flex-direction:column;justify-content:center}
        .c3qa h1{font-size:150px;line-height:1.02;letter-spacing:-.02em}
        .c3qa .ty{margin-top:30px;font:400 44px/1.3 var(--sans);color:var(--muted)}
        .c3qa .o-logo{display:flex;align-items:center;gap:16px;margin-top:56px;font:500 26px/1 var(--sans);color:var(--muted)}
        .c3qa .o-logo img{width:40px;height:40px}
        .c3qa .o-qr{position:absolute;right:140px;top:50%;transform:translateY(-50%);width:560px;padding:44px;text-align:center}
        .c3qa .o-qr .q{background:#fff;border-radius:16px;padding:34px;border:1.6px solid var(--rule)}
        .c3qa .o-qr .q img{width:410px;height:410px;display:block}
        .c3qa .o-qr .lbl{display:block;margin:34px 0 12px}
        .c3qa .o-qr .url{font:500 34px/1.2 var(--mono);color:var(--ink)}
      </style>
      <div class="o-left">
        <h1>Questions?</h1>
        <div class="ty">Thank you</div>
        <div class="o-logo"><img src="assets/baml-logomark-black.svg" alt="">Aaron Villalpando · Boundary</div>
      </div>
      <div class="o-qr panel">
        <div class="q"><img src="assets/qr-cloud.svg" alt="QR code for cloud.boundaryml.com"></div>
        <span class="lbl">Try it</span>
        <div class="url">cloud.boundaryml.com</div>
      </div>`,
  });
})();
