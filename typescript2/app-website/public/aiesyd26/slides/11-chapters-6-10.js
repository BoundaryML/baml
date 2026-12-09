// Workshop chapters 6 to 10 (section "tools"). Each chapter follows the rhythm in
// OUTLINE.md "Part B": title, problem, architecture before/after with a turn, one picture,
// checkout + run, the prompt slide(s), checkpoint. Everything on screen comes from the guide
// (page/workshop.src.html, #observe to #persist) and the step-6 to step-10 git tags.
(() => {
  const g = (a) => `<a href="#${a}">#${a}</a>`;

  // shared styles for this file's pictures; scoped by kind classes c2...
  const css = `<style>
    /* commands in the prompt bubble read better in mono */
    .slide[data-id="ch6-prompt"] .pp .bubble.user{font:400 34px/1.5 var(--mono);max-width:1560px}
    .slide[data-id="ch9-prompt"] .pp .bubble.user{font:400 52px/1.3 var(--mono)}

    /* ch6: the span waterfall (guide #query, .wf) */
    .c2wf .term{position:absolute;left:140px;top:290px;width:1640px}
    .c2wf .wf{position:absolute;left:140px;right:140px;top:640px;padding:26px 32px 22px;border-radius:12px;background:var(--panel);border:1.6px solid var(--rule)}
    .c2wf .wf-row,.c2wf .wf-axis{display:grid;grid-template-columns:200px minmax(0,1fr) 130px;gap:24px;align-items:center}
    .c2wf .wf-row{height:66px;font:500 28px/1 var(--mono);color:var(--ink)}
    .c2wf .wf-row .ms{text-align:right;font:500 30px/1 var(--sans);color:var(--ink);font-variant-numeric:tabular-nums}
    .c2wf .wf-track{position:relative;height:46px;border-left:2px solid var(--rule)}
    .c2wf .wf-bar{position:absolute;top:3px;bottom:3px;left:var(--l);width:0;border-radius:9px;border:2.4px solid var(--lime-b);background:var(--lime);
      opacity:0;transition:width .9s cubic-bezier(.22,1,.36,1),opacity .2s}
    .c2wf .wf-bar.code{border-color:var(--blue-b);background:var(--blue)}
    .c2wf .wf-bar.go{width:var(--w);opacity:1}
    .c2wf .wf-axis{margin-top:10px;font:400 22px/1 var(--sans);color:var(--faint);font-variant-numeric:tabular-nums}
    .c2wf .wf-axis>span:nth-child(2){display:flex;justify-content:space-between}

    /* ch6: the trace directive */
    .c2code .code{position:absolute;left:140px;width:1640px}

    /* ch7: the reflection mirror (guide #about-reflection, .mirror) */
    .c2mir .mir{position:absolute;left:140px;right:140px;top:300px;display:grid;grid-template-columns:minmax(0,1fr) 40px minmax(0,1fr);gap:0 28px;
      padding:30px 34px 34px;border-radius:12px;background:var(--panel);border:1.6px solid var(--rule)}
    .c2mir .mir h4{margin:0 0 20px;font:500 20px/1 var(--sans);letter-spacing:.08em;text-transform:uppercase;color:var(--faint)}
    .c2mir .glass{grid-area:1/2/5/3;justify-self:center;width:6px;border-radius:999px;background:var(--node)}
    .c2mir .msrc,.c2mir .mval{height:150px;margin-bottom:16px;padding:18px 22px;border:2px solid var(--node);border-radius:12px;background:var(--bg);
      font:400 22px/1.5 var(--mono);color:var(--ink);display:flex;flex-direction:column;justify-content:center;overflow-wrap:anywhere}
    .c2mir .mval{border-color:var(--lime-b);background:var(--lime)}
    .c2mir .mval i{font-style:normal;color:var(--lime-t)}
    .c2mir .mval b{font-weight:500;color:var(--ink)}
    .c2mir .msrc i{font-style:normal;color:#8A8784}

    /* ch7, ch10: a terminal replay with the prompt in the corner */
    .c2watch .term{position:absolute;left:140px;top:300px;width:1180px}

    /* ch8: the catalog (guide #search-how, .cat) */
    .c2cat .cat{position:absolute;left:140px;right:140px;top:290px;display:grid;grid-template-columns:minmax(0,.82fr) minmax(0,1.18fr);gap:24px;align-items:start}
    .c2cat .cp{padding:26px 28px 28px;border-radius:12px;background:var(--panel);border:1.6px solid var(--rule)}
    .c2cat h4{margin:0 0 18px;font:500 20px/1 var(--sans);letter-spacing:.08em;text-transform:uppercase;color:var(--faint)}
    .c2cat ul{list-style:none;margin:0;padding:0;display:grid;gap:10px}
    .c2cat li{padding:11px 18px;border:2px solid var(--node);border-radius:10px;background:var(--bg);font:400 24px/1.35 var(--mono);color:var(--ink);
      transition:border-color .3s var(--ease),box-shadow .3s var(--ease)}
    .c2cat li small{display:block;font:400 19px/1.35 var(--sans);color:var(--muted)}
    .c2cat li.dim{color:var(--faint);border-style:dashed}
    .c2cat li .found{margin-left:14px;font:500 16px/1 var(--sans);letter-spacing:.06em;text-transform:uppercase;color:var(--accent);opacity:0;transition:opacity .3s}
    .c2cat li.hit{border-color:var(--accent);box-shadow:0 0 0 4px var(--accent-soft)}
    .c2cat li.hit .found{opacity:1}
    .c2cat .q{display:inline-block;margin:0 0 16px;padding:8px 20px;border:2px solid var(--blue-b);border-radius:999px;background:var(--blue);color:var(--blue-t);font:400 24px/1.3 var(--mono)}

    /* ch9: 27 spans, 12 that matter */
    .c2sp .cmd{position:absolute;left:140px;top:300px;font:400 24px/1.4 var(--mono);color:var(--muted)}
    .c2sp .cmd b{color:var(--accent);font-weight:400}
    .c2sp .grid{position:absolute;left:140px;top:380px;width:1180px;padding:24px 30px;border-radius:12px;background:var(--panel);border:1.6px solid var(--rule)}
    .c2sp .row{display:grid;grid-template-columns:400px minmax(0,1fr) 50px;align-items:center;height:92px;transition:opacity .45s var(--ease)}
    .c2sp .row .k{font:400 24px/1.3 var(--mono);color:var(--ink)}
    .c2sp .row .k small{display:block;font-size:20px;color:var(--muted)}
    .c2sp .row .n{text-align:right;font:500 30px/1 var(--sans);color:var(--ink);font-variant-numeric:tabular-nums}
    .c2sp .tiles{display:flex;gap:10px}
    .c2sp .tiles i{width:44px;height:44px;border-radius:8px;border:2px solid var(--node);background:var(--bg);
      transition:background .35s var(--ease),border-color .35s var(--ease)}
    .c2sp .row.bad .tiles i{border-color:var(--bad);background:#FDECEA}
    .c2sp .row.bad .k small{color:var(--bad)}
    .c2sp .row.dim{opacity:.25}
    .c2sp .row.keep .tiles i{border-color:var(--lime-b);background:var(--lime)}
    .c2sp .big{position:absolute;left:1400px;top:420px;width:380px}
    .c2sp .big .v{position:absolute;left:0;top:0;font:500 190px/1 var(--sans);color:var(--ink);font-variant-numeric:tabular-nums;transition:opacity .45s var(--ease)}
    .c2sp .big .v.keep{color:var(--lime-t)}
    .c2sp .big .lbl{position:absolute;left:8px;top:214px}

    /* ch10: save on every way out */
    .c2def .code{position:absolute;left:140px;top:280px;width:1640px}
    .c2def .code .ln{transition:background .35s var(--ease)}
    .c2def .exits{position:absolute;left:140px;top:772px;width:1640px;height:220px}
    .c2def .ex{position:absolute;left:0;width:200px;height:56px;border:2px solid var(--node);border-radius:999px;background:var(--bg);
      font:500 26px/52px var(--sans);text-align:center;color:var(--muted);transition:background .35s var(--ease),border-color .35s var(--ease),color .35s var(--ease)}
    .c2def .ex.on{border-color:var(--accent);color:var(--accent);box-shadow:0 0 0 5px var(--accent-soft)}
    .c2def .ex.err.on{border-color:var(--bad);color:var(--bad);box-shadow:0 0 0 5px #F8DDD8}
    .c2def .sv{position:absolute;top:66px;height:90px;padding:0 28px;border:2.4px solid var(--node);border-radius:14px;background:var(--bg);
      display:flex;flex-direction:column;justify-content:center;font:500 26px/1.25 var(--mono);color:var(--ink);transition:background .35s var(--ease),border-color .35s var(--ease)}
    .c2def .sv small{font:400 20px/1.3 var(--sans);color:var(--muted)}
    .c2def .sv.on{background:var(--lime);border-color:var(--lime-b);color:var(--lime-t)}
    .c2def svg.edges path{stroke-width:2.6px}
    .c2def svg.edges path.on{stroke:var(--accent)}
    .c2def svg.edges path.err{stroke:var(--bad)}
  </style>`;

  // ======================================================================== chapter 6
  Deck.chapter(6, [
    "Chapter 6. The agent now writes and runs code we never see. Before we give it more freedom, we make sure we can see what it did. Guide: " + g("observe") + ".",
  ]);
  Deck.problem(6, "We can't see what it did.", [
    "When an answer is slow or wrong, we can't tell which model call or which program it came from. The code it wrote is gone by the time we look.",
  ]);
  Deck.add({
    id: "ch6-arch", section: "tools", kind: "head",
    notes: [
      "Where we are after chapter 5: the loop, the model, the sandbox that runs the model's code.",
      "What we add: Boundary Cloud. It isn't new code in our process; it's where the spans go. This is one of the strict parts: we decide what gets recorded, not the model.",
      "One turn: the loop runs a step in the sandbox, and every model call and every program sends a span to Boundary Cloud. Guide: " + g("trace") + ".",
    ],
    html: `<div class="kicker">Chapter 6</div><h2>Send every call to Boundary Cloud</h2>
      ${Deck.arch({ chapter: 6, build: 1, turn: { at: 2, path: "spans: loop sandbox cloud | every model call and program" } })}`,
  });
  Deck.add({
    id: "ch6-code", section: "tools", kind: "head c2code",
    notes: [
      "AI functions record spans already. To record a plain function too, like <code>run_code</code>, we add one directive above it. Every call becomes a span with its source, result and error. Guide: " + g("trace") + ".",
      "Then we label everything one chat turn records with the chat's id, using <code>trace.context</code>. That lets us find a whole turn later. We come back to this context in chapter 15.",
    ],
    html: `${css}<div class="kicker">Chapter 6</div><h2>One line to trace a function</h2>
      ${Deck.code("c2-ch6-sandbox", { file: "baml_src/agent/sandbox.baml", hl: "2", size: 30, style: "top:310px" })}
      <div data-at="1">${Deck.code("c2-ch6-chat", { file: "baml_src/chat.baml", hl: "1", size: 26, style: "top:690px" })}</div>`,
  });
  Deck.add({
    id: "ch6-wf", section: "tools", kind: "head c2wf",
    notes: [
      "This is the query you'll run in a minute, and its real output: three spans from one turn. Guide: " + g("query") + ".",
      "Here they are drawn to scale, oldest first. The model choosing the first step: <code>user.NextStep</code>, 5.67 seconds.",
      "Then the program it wrote: <code>user.run_code</code>, 0.23 seconds.",
      "Then the model again, 4.21 seconds, to write the reply. About 10 seconds of thinking, a quarter of a second of code. That's why one program beats ten tool calls: every round trip is another few seconds of model.",
    ],
    html: `${css}<div class="kicker">Chapter 6</div><h2>About 10 s of thinking. 0.23 s of code.</h2>
      ${Deck.term("step-6", [
        `$ baml query "SELECT span_name, status, duration / 1e6 AS ms FROM spans WHERE span_name IN ('user.NextStep', 'user.run_code') ORDER BY start_time DESC LIMIT 4"`,
        "note: querying Boundary Cloud; `baml local recordings query` queries this project's local recordings",
        "3 row(s)",
        "span_name      status           ms",
        "user.NextStep  return  4205.873504",
        "user.run_code  return   225.162208",
        "user.NextStep  return  5666.252785",
      ], { size: 20 })}
      <div class="wf">
        <div class="wf-row"><span class="mono">NextStep</span><div class="wf-track"><i class="wf-bar" style="--l:0%;--w:56.2%" data-on="1:go"></i></div><span class="ms" data-at="1">5.67 s</span></div>
        <div class="wf-row"><span class="mono">run_code</span><div class="wf-track"><i class="wf-bar code" style="--l:56.2%;--w:2.2%" data-on="2:go"></i></div><span class="ms" data-at="2">0.23 s</span></div>
        <div class="wf-row"><span class="mono">NextStep</span><div class="wf-track"><i class="wf-bar" style="--l:58.4%;--w:41.6%" data-on="3:go"></i></div><span class="ms" data-at="3">4.21 s</span></div>
        <div class="wf-axis"><span></span><span><span>0 s</span><span>5 s</span><span>10.1 s</span></span><span></span></div>
      </div>`,
  });
  Deck.add({
    id: "ch6-run", section: "tools", kind: "head",
    notes: [
      "Check out the tag. Set your project in <code>baml.toml</code> under <code>[boundary]</code>, as <code>&lt;your-org&gt;/agent-workshop</code>, create the project once, and start the server. Then send any chat message, so there are spans to query. Guide: " + g("trace") + ".",
    ],
    html: `<div class="kicker">Chapter 6</div><h2>Check out, run</h2>${Deck.checkout(6, [
      "# set [boundary] project = \"<your-org>/agent-workshop\" in baml.toml",
      "$ baml cloud projects create agent-workshop --org <your-org>",
      "agent-workshop",
      "  Environments  production",
      "$ baml run main",
      "[INFO] Listening on http://127.0.0.1:4321",
    ])}`,
  });
  Deck.prompt(6, {
    text: `baml query "SELECT span_name, status, duration / 1e6 AS ms FROM spans WHERE span_name IN ('user.NextStep', 'user.run_code') ORDER BY start_time DESC LIMIT 4"`,
    look: "Send a chat message first. Model calls take seconds; <code>run_code</code> doesn't.",
    notes: [
      "This one goes in a terminal, not the chat. Send the agent any message first, then run the query. <code>baml cloud recordings schema</code> lists the tables and columns if you want to write your own. Keep this query handy: in chapter 9 we turn queries like it into a dashboard. Guide: " + g("query") + ".",
    ],
  });
  Deck.checkpoint(6, "Every model call and program is a span.", [
    "Spans keep their inputs and outputs, so a failing run can become a test. And the traces are ours: the model can't turn them off. Questions? Guide: " + g("query") + ".",
  ]);

  // ======================================================================== chapter 7
  Deck.chapter(7, [
    "Chapter 7: the agent keeps the code it writes. This is rung 3 on the ladder. Guide: " + g("save-tools") + ".",
  ]);
  Deck.problem(7, "It rewrites the same code every time.", [
    "Ask about Hacker News in a new chat and it writes the same fetching code all over again. What if we could tell it: make that a tool? Guide: " + g("problem") + ".",
  ]);
  Deck.add({
    id: "ch7-arch", section: "tools", kind: "head",
    notes: [
      "Before: the loop, the sandbox, and the traces from chapter 6.",
      "Three new boxes. A toolbox that validates, saves and loads tools. Reflection, which reads their signatures for the UI and the prompt. And a fake mail API on the same server, somewhere safe to send email. Nothing is delivered; it appends to <code>.data/outbox.jsonl</code>. We use it in chapters 8 and 11. Guide: " + g("mail-api") + ".",
      "Saving a tool: the model writes it, the sandbox compiles it with every other saved tool, and the toolbox checks it and writes it to <code>agent_tools/</code>.",
      "In any later chat: the toolbox loads every saved tool, reflection lists their signatures, and they go into the prompt. So the model just calls <code>tools.hn_top_stories(5)</code>. Guide: " + g("tools-how") + ".",
    ],
    html: `<div class="kicker">Chapter 7</div><h2>Give it somewhere to keep code</h2>
      ${Deck.arch({ chapter: 7, build: 1, turns: [
        { at: 2, path: "save a tool: loop sandbox toolbox+ | compiled, checked, saved" },
        { at: 3, path: "a later chat: toolbox reflection loop model | listed in every prompt" },
      ] })}`,
  });
  Deck.add({
    id: "ch7-mirror", section: "tools", kind: "head c2mir",
    notes: [
      "The tools didn't exist when we wrote our program, so we can't hard-code a list. The program has to look at itself while it runs. That's reflection. On the left, code as you wrote it. Guide: " + g("about-reflection") + ".",
      "On the right, the same things as values. <code>reflect.signature</code> gives you a function's doc comment. That's where a tool's description comes from.",
      "<code>reflect.Type.of</code> gives you a class's fields.",
      "And <code>reflect.Package.current().globals()</code> lists every constant. All outputs from real runs. Code mode is the <code>eval</code> half; reflection is the other half: it tells you what's there to call. Try them in the guide's playground: " + g("reflect-api") + ".",
    ],
    html: `${css}<div class="kicker">Chapter 7</div><h2>Which tools exist? Ask the program.</h2>
      <div class="mir">
        <h4 style="grid-area:1/1">your program</h4><span class="glass"></span><h4 style="grid-area:1/3">at runtime</h4>
        <div class="msrc mono" style="grid-area:2/1"><span><i>/// Sends an HTTP request ...</i></span><span>function http_request(url: string, ...) -&gt; HttpResult</span></div>
        <div class="mval mono" style="grid-area:2/3" data-at="1"><i>reflect.signature(http_request).docstring</i><b>"Sends an HTTP request ..."</b></div>
        <div class="msrc mono" style="grid-area:3/1">class HttpResult { status: int, body: string }</div>
        <div class="mval mono" style="grid-area:3/3" data-at="2"><i>reflect.Type.of&lt;HttpResult&gt;().as_class()?.fields()</i><b>["status: int", "body: string"]</b></div>
        <div class="msrc mono" style="grid-area:4/1">const MAX_BODY_CHARS = 20000;</div>
        <div class="mval mono" style="grid-area:4/3" data-at="3"><i>reflect.Package.current().globals()</i><b>["root.MAX_BODY_CHARS", ...]</b></div>
      </div>`,
  });
  Deck.add({
    id: "ch7-run", section: "tools", kind: "head",
    notes: [
      "Check out the tag, start it, and open a new chat. It starts with nothing but <code>http_request</code>. Guide: " + g("exercise") + ".",
    ],
    html: `<div class="kicker">Chapter 7</div><h2>Check out, run</h2>${Deck.checkout(7, [
      "$ baml run main",
      "[INFO] Listening on http://127.0.0.1:4321",
      "# open a new chat",
    ])}`,
  });
  const p7 = "Save a tool named hn_top_stories(limit: int) that returns the top Hacker News stories with title, url, points and comment count. Then save a tool named pokemon(name: string) that returns a pokemon's types, abilities and base stats. Try both.";
  Deck.prompt(7, {
    text: p7,
    look: "Both tools appear in the <b>Tools</b> panel as they're saved.",
    notes: [
      "The agent rebuilds the Hacker News and Pokémon tools itself. Keep an eye on the Tools panel. Guide: " + g("exercise") + ".",
    ],
  });
  Deck.add({
    id: "ch7-watch", section: "tools", kind: "head c2watch",
    notes: [
      "What a real run looks like. The first tool saves on the first try. Guide: " + g("exercise") + ".",
      "The second one doesn't compile: there's no <code>lower</code> on a string. <code>Toolbox.save</code> compiles a new tool together with every saved tool before it writes anything, so the error goes back to the model. Guide: " + g("validate-save") + ".",
      "It fixes its own code and saves again.",
      "Then it uses both saved tools in one program.",
      "And replies. Now open a second chat and ask for the top 5 stories: it calls <code>tools.hn_top_stories(5)</code> instead of the raw API. More to try: \"Make yourself a tool that gets the current weather for any city.\"",
    ],
    html: `${css}<div class="kicker">Chapter 7</div><h2>It fails a check, then fixes it</h2>
      ${Deck.term("step-7", [
        "create_tool  hn_top_stories   saved hn_top_stories(limit: int) -> HnStory[]",
        [1, "create_tool  pokemon          tool not saved: compile error:"],
        [1, "                              pokemon.baml:44: type `string` has no member `lower`"],
        [2, "create_tool  pokemon          saved pokemon(name: string) -> Pokemon"],
        [3, "run_code     Try both saved tools: top 5 HN stories and pikachu's data."],
        [4, "reply        I saved both tools and ran each one successfully."],
      ], { size: 22 })}
      ${Deck.promptCorner(p7)}`,
  });
  Deck.checkpoint(7, "It writes, checks, saves and reuses tools.", [
    "Rung 3: the agent keeps and edits its own code. Reflection lists the tools and describes them to the model. The checks stay ours: a snake_case name, it compiles with every other tool, and it has a <code>///</code> doc comment. Questions? Guide: " + g("mail-api") + " (checkpoint for steps 6 and 7).",
  ]);

  // ======================================================================== chapter 8
  const p8 = "send email to vbv@boundaryml.com that theres food in fridge.";
  Deck.chapter(8, [
    "Chapter 8. Remember the request from Act 1 that broke the static workflow? Email Bob today's top HN stories, skip crypto. There was no branch for it. This chapter is where the agent handles that kind of request: it finds the mail API itself. Guide: " + g("search") + ".",
  ]);
  Deck.problem(8, "It can't find the mail API.", [
    "Things that aren't in the prompt don't exist. Our server hosts a mail API since chapter 7, but nothing tells the model. And everything that is in the prompt is paid for on every step: about 230 characters per saved tool, so 300 tools would be around 70,000 characters per model call. Guide: " + g("search-why") + ".",
  ]);
  Deck.prompt(8, {
    text: p8, part: [1, 2],
    look: "Still on <code>step-7</code>. It asks you for the endpoint.",
    notes: [
      "Before you check out anything new: still on step 7, ask for an email and don't say how. The real reply: \"I don't have an email tool ... If you give me the API endpoint, I can make a send_email tool.\" So you'd have to read the docs for the agent. With 50 services, that's your whole day. Nothing is delivered either way: it's the fake mail API. Guide: " + g("search-why") + ".",
    ],
  });
  Deck.add({
    id: "ch8-arch", section: "tools", kind: "head",
    notes: [
      "Before: the toolbox, reflection and the mail API from chapter 7. The mail API is there; the model just doesn't know.",
      "New: search. Two tools, <code>host.search</code> and <code>host.describe</code>, that read one catalog of everything the agent can call. The prompt only says the catalog exists.",
      "A request: the loop's prompt mentions search, the model's program looks the mail API up, then its own code calls it in the sandbox. Guide: " + g("search-how") + ".",
    ],
    html: `<div class="kicker">Chapter 8</div><h2>Look it up, then call it</h2>${Deck.arch({ chapter: 8, build: 1, turn: 2 })}`,
  });
  Deck.add({
    id: "ch8-catalog", section: "tools", kind: "head c2cat",
    notes: [
      "On the left, what's in the prompt on every step: the first built-in tool, the two lookup tools, and saved tools at one line each. On the right, the catalog: everything, looked up on demand. Guide: " + g("search-how") + ".",
      "A search for \"send email\".",
      "Best match: <code>mail.send</code>, score 6. Search scores each word: 3 when it names the path (\"email\" contains <code>mail</code>), 1 when it's only in the description. Crude, and enough. An HTTP API has no BAML signature, so we wrote its declaration down once, in <code>SERVICES</code>.",
      "Then <code>host.describe</code>, score 2: its own docs mention mail.",
      "Then <code>http_request</code>, score 1. <code>describe</code> returns the full declaration of any of these, and hands standard-library paths like <code>baml.fs</code> to the toolchain's own <code>baml describe</code>, so the model checks instead of guessing. \"Search first\" lives in the tools' <code>///</code> docs, not the system prompt.",
    ],
    html: `${css}<div class="kicker">Chapter 8</div><h2>Keep the catalog outside the prompt</h2>
      <div class="cat">
        <div class="cp"><h4>In the prompt, every step</h4><ul>
          <li><code>host.http_request(url, ...)</code><small>the first built-in tool</small></li>
          <li><code>host.search(query)</code><small>find tools and APIs by keyword</small></li>
          <li><code>host.describe(target)</code><small>the full declaration of one</small></li>
          <li><code>tools.pokemon_types(name) -&gt; string[]</code><small>saved tools: one line each</small></li>
        </ul></div>
        <div class="cp"><h4>In the catalog, on demand</h4>
          <div class="q mono" data-at="1">search("send email")</div>
          <ul>
            <li data-on="2:hit"><code>mail.send</code><span class="found">score 6</span><small>Sends an email through the workshop's fake mail API.</small></li>
            <li data-on="3:hit"><code>host.describe</code><span class="found">score 2</span><small>... "tools.send_email", "mail.send" ...</small></li>
            <li data-on="4:hit"><code>host.http_request</code><span class="found">score 1</span><small>Sends an HTTP request ...</small></li>
            <li><code>tools.pokemon_types</code><small>Gets a Pokemon's types from PokeAPI.</small></li>
            <li class="dim"><code>baml.fs, baml.http, baml.json, ...</code><small>the standard library, through baml describe</small></li>
          </ul>
        </div>
      </div>`,
  });
  Deck.add({
    id: "ch8-run", section: "tools", kind: "head",
    notes: [
      "Now check out step 8 and start it again. Guide: " + g("search-run") + ".",
    ],
    html: `<div class="kicker">Chapter 8</div><h2>Check out, run</h2>${Deck.checkout(8, [
      "$ baml run main",
      "[INFO] Listening on http://127.0.0.1:4321",
    ])}`,
  });
  Deck.prompt(8, {
    text: p8, part: [2, 2],
    look: "It runs <code>host.describe(\"mail\")</code>, then POSTs to <code>/mail/send</code>.",
    notes: [
      "The same request. The real run: its first program is one line, <code>host.describe(\"mail\")</code>. Its second program POSTs to <code>/mail/send</code> and gets <code>200 {\"status\":\"sent\"}</code>. Then: \"This is a fake mail API, so nothing was actually delivered.\" Also try: \"What does baml.fs let you do?\" It answers from <code>describe(\"baml.fs\")</code>, not from memory. Guide: " + g("search-try") + ".",
    ],
  });
  Deck.checkpoint(8, "No branch needed: it finds the API itself.", [
    "The prompt says what exists; <code>describe</code> says how to call it, when the agent needs it. And here's the callback: this is the request from Act 1 that the static workflow had no branch for. The agent has no branch for it either, and doesn't need one: it looks up the mail API and writes the steps. Rung 2: it writes the whole program. Questions? Guide: " + g("search-try") + ".",
  ], {
    sub: `<div style="display:flex;align-items:center;gap:28px;margin-bottom:34px"><span class="lbl">Earlier</span><span class="bubble user">Email Bob today's top HN stories. Skip crypto.</span></div>Questions?`,
  });

  // ======================================================================== chapter 9
  Deck.chapter(9, [
    "Chapter 9: our own view of the traces. Can be demo-only if we're short on time. Guide: " + g("dashboard") + ".",
  ]);
  Deck.problem(9, "The trace viewer shows plumbing.", [
    "Boundary's trace viewer shows everything BAML records, not what our agent did. Guide: " + g("dashboard-why") + ".",
  ]);
  Deck.add({
    id: "ch9-arch", section: "tools", kind: "head",
    notes: [
      "Before: spans already go to Boundary Cloud, since chapter 6.",
      "This chapter adds no box in our process. It adds a dashboard in Boundary Cloud: one HTML file that queries the spans with SQL.",
      "To try it locally, our server serves it at <code>/dashboard</code>, with a small shim that sends each query through <code>baml query</code>. Guide: " + g("dashboard-preview") + ".",
    ],
    html: `<div class="kicker">Chapter 9</div><h2>Your own dashboard, in your own words</h2>
      ${Deck.arch({ chapter: 9, build: 1, turn: { at: 2, path: "a query: browser server cloud | /dashboard, through baml query" } })}`,
  });
  const rowsSp = [
    ["future", "return", 11, ""],
    ["future", "cancel_error", 4, "1:bad"],
    ["function", "return", 9, "2:keep"],
    ["network_span", "return", 3, "2:keep"],
  ];
  Deck.add({
    id: "ch9-spans", section: "tools", kind: "head c2sp",
    notes: [
      "One real turn, the Pokémon one, recorded 27 spans. This query groups them by type and status. Guide: " + g("dashboard-why") + ".",
      "Four show up red as <code>cancel_error</code>. Nothing went wrong: those are our own timers, the <code>run_code</code> watchdog from chapter 5, cancelled on purpose.",
      "15 of the 27 are futures, one per <code>spawn</code>, lambdas included. Plumbing. Only 12 are things we'd want to see: our functions and the HTTP requests. So we build our own view with only those, labeled in our words.",
    ],
    html: `${css}<div class="kicker">Chapter 9</div><h2>27 spans. 12 that matter.</h2>
      <div class="cmd"><b>$</b> baml query "SELECT s.span_type, s.status, count(*) AS n FROM spans s ... GROUP BY 1, 2"</div>
      <div class="grid">
        ${rowsSp.map(([t, s, n, on]) => `<div class="row" data-on="${t === "future" ? "2:dim " : ""}${on}">
          <span class="k mono">${t}<small>${s}</small></span>
          <span class="tiles">${"<i></i>".repeat(n)}</span><span class="n">${n}</span></div>`).join("")}
      </div>
      <div class="big"><span class="v" data-until="1">27</span><span class="v keep" data-at="2" data-anim="fade">12</span><span class="lbl">spans in one turn</span></div>`,
  });
  Deck.add({
    id: "ch9-run", section: "tools", kind: "head",
    notes: [
      "Check out the tag and start it. The dashboard is <code>dashboards/agent.html</code>: tiles for turns, code runs, saved tools and errors; the actions the model chose; and a trace page per turn that skips every future. Then upload it to Boundary Cloud. Tip from the guide: ask your coding agent to write a dashboard like this, with the output of <code>baml cloud recordings schema</code> and the rules in " + g("dashboard-rules") + ".",
    ],
    html: `<div class="kicker">Chapter 9</div><h2>Check out, run</h2>${Deck.checkout(9, [
      "$ baml run main",
      "# open http://127.0.0.1:4321/dashboard, then upload it",
      "$ baml cloud dashboards create dashboards/agent.html --key agent --name \"Agent activity\"",
      "  ID        dsh_a62550dec30044ab99d9f2983d643e6f",
    ], { size: 26 })}`,
  });
  Deck.prompt(9, {
    text: "http://127.0.0.1:4321/dashboard",
    look: "Chat with the agent again and watch new rows pop up.",
    notes: [
      "Open the dashboard in a second tab, then chat with the agent. Click a turn: every step is one row, and a click shows the model's reason, the program, the result, or the HTTP request and response. Guide: " + g("dashboard-preview") + ".",
    ],
  });
  Deck.checkpoint(9, "Now we see the agent, not the plumbing.", [
    "Filter by span name and type, and label rows in your own words. A Boundary dashboard is one HTML file with no network, hash routes, and every view your own. Questions? Guide: " + g("dashboard-preview") + ".",
  ]);

  // ======================================================================== chapter 10
  const p10 = "What are the top 3 stories on Hacker News right now?";
  Deck.chapter(10, [
    "Chapter 10: chats that survive a restart. Guide: " + g("persist") + ".",
  ]);
  Deck.problem(10, "Chats vanish on restart.", [
    "Restart the server right now and every chat is gone. Conversations only live in memory.",
  ]);
  Deck.add({
    id: "ch10-arch", section: "tools", kind: "head",
    notes: [
      "Before: everything so far. The conversation lives in the agent loop's memory.",
      "New: a chat store. One JSON file per chat, in <code>.data/chats/</code>.",
      "One turn: the browser sends a message, the server loads the chat, the loop runs, and the chat is saved on the way out. Guide: " + g("save-chats") + ".",
    ],
    html: `<div class="kicker">Chapter 10</div><h2>One JSON file per chat</h2>
      ${Deck.arch({ chapter: 10, build: 1, turn: { at: 2, path: "a turn: browser server loop chats+ | saved on every way out" } })}`,
  });
  // the three ways out of a turn, each into the same defer
  const EX = [["reply", 0, ""], ["error", 78, "err"], ["panic", 156, "err"]];
  const SV = 520, FI = 1060; // left of the save node and the file node
  Deck.add({
    id: "ch10-defer", section: "tools", kind: "head c2def",
    notes: [
      "<code>respond</code> runs one turn. It loads the chat, or starts one titled after your message. The <code>defer</code> block runs when the function exits, however it exits. Guide: " + g("save-chats") + ".",
      "The normal way out: the agent replies, and <code>defer</code> saves the chat.",
      "An error: say the model call fails. The turn ends early, and <code>defer</code> still saves.",
      "A panic, for example a cancellation from chapter 5's watchdog. <code>defer</code> blocks still run while it unwinds. One save, every way out, and we never wrote it three times. The store writes with <code>baml.fs.write_atomic</code>, so a crash never leaves half a file.",
    ],
    html: `${css}<div class="kicker">Chapter 10</div><h2>Save on every way out</h2>
      ${Deck.code("c2-ch10-respond", { file: "baml_src/chat.baml", size: 24, lineAttrs: { 4: 'data-on="1:hl"', 5: 'data-on="1:hl"', 6: 'data-on="1:hl"' } })}
      <div class="exits">
        <svg class="edges" viewBox="0 0 1640 220" style="width:1640px;height:220px">
          <defs><marker id="c2-ah" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M0 0L10 5L0 10z" fill="var(--edge)" stroke="none"/></marker></defs>
          ${EX.map(([, y, c], i) => `<path d="M200 ${y + 28} C ${SV - 160} ${y + 28}, ${SV - 160} 111, ${SV - 4} 111" marker-end="url(#c2-ah)" data-on="${i + 1}-${i + 1}:${c ? "err" : "on"}"/>`).join("")}
          <path d="M${SV + 404} 111 L${FI - 4} 111" marker-end="url(#c2-ah)"/>
        </svg>
        ${EX.map(([t, y, c], i) => `<div class="ex ${c}" style="top:${y}px" data-on="${i + 1}-${i + 1}:on">${t}</div>`).join("")}
        <div class="sv" style="left:${SV}px;width:400px" data-on="1:on">STORE.save(chat)<small>in defer</small></div>
        <div class="sv" style="left:${FI}px;width:580px" data-on="1:on">.data/chats/persist-demo.json<small>one file per chat</small></div>
      </div>`,
  });
  Deck.add({
    id: "ch10-run", section: "tools", kind: "head",
    notes: [
      "Check out the tag and start it. Guide: " + g("save-chats") + ".",
    ],
    html: `<div class="kicker">Chapter 10</div><h2>Check out, run</h2>${Deck.checkout(10, [
      "$ baml run main",
      "[INFO] Listening on http://127.0.0.1:4321",
    ])}`,
  });
  Deck.prompt(10, {
    text: p10,
    look: "Then Ctrl+C, <code>baml run main</code>, reload. It's still there.",
    notes: [
      "Send any message; this is the one from the guide's run. Then stop the server with Ctrl+C, start it again, reload the page, and open the chat from the sidebar. Guide: " + g("save-chats") + ".",
    ],
  });
  Deck.add({
    id: "ch10-restart", section: "tools", kind: "head c2watch",
    notes: [
      "After one message, stop the server and start it again: a fresh process, nothing in memory.",
      "The chat is a file on disk.",
      "And the chat list still has it, titled after the first message. Open it: the saved turns replay through the same UI events, so it looks exactly like it did live. Guide: " + g("events") + ".",
    ],
    html: `${css}<div class="kicker">Chapter 10</div><h2>Ctrl+C. Start it again. Reload.</h2>
      ${Deck.term("step-10", [
        "# after one message, stop the server and start it again",
        "$ baml run main",
        "[INFO] Listening on http://127.0.0.1:4321",
        [1, "$ ls .data/chats"],
        [1, "persist-demo.json"],
        [2, "$ curl -s localhost:4321/api/chats"],
        [2, "[{\"id\":\"persist-demo\",\"title\":\"What are the top 3 stories on Hacker News right now?\",\"updated_at\":\"2026-12-08T04:28:21.305638Z\"}]"],
      ], { size: 24 })}
      ${Deck.promptCorner(p10)}`,
  });
  Deck.checkpoint(10, "Chats survive a restart—and every exit.", [
    "A chat is a typed <code>Conversation</code>, saved as one JSON file. The UI only knows what the loop emits, so a new state is a new event type. Next: the agent repairs a broken tool. Questions? Guide: " + g("events") + ".",
  ]);
})();
