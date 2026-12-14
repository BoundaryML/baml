// Workshop chapters 1 to 5: setup, dynamic compilation, a first agent, our own loop, code mode.
// Every prompt, command, transcript and code block is from page/workshop.src.html (sections 1 to 5)
// or the repo's git tags. Code sources: talk/deck/code/c1-*.baml.
(() => {
  const g = (a) => `<a href="#${a}">#${a}</a>`;

  // shared styles: a heading at the top left, or on the left beside tall code ("split")
  const css = `<style>
    .c1 .code,.c1 .term{position:absolute}
    .c1.split h2{max-width:600px;font-size:64px}
    .c1.c1narrow h2{max-width:480px}
    .c1 h2 code{font-size:.8em}
    .c1 .cap{position:absolute;font:400 22px/1.4 var(--sans);color:var(--muted)}
  </style>`;

  // =====================================================================================
  // Chapter 1: Overview (setup)
  // =====================================================================================
  Deck.chapter(1, [
    `Chapter 1 is setup. By the end of it, everyone has BAML installed, is logged in to Boundary Cloud, and has a server running on port 4321. Guide: ${g("overview")}.`,
  ]);

  Deck.add({
    id: "ch1-arch", section: "primer", kind: "head c1",
    notes: [
      `This is the whole system from the last section, ghosted. We start with the two boxes that pulse: a browser and one BAML process. Guide: ${g("what-you-build")}.`,
      "Step 1 builds them: <code>web/index.html</code> and a <code>baml.http.Server</code> that streams events back over SSE.",
      "One message, all the way through: the browser posts it, the server answers. For now it just echoes you back.",
    ],
    html: `${css}<div class="kicker">Chapter 1</div><h2>A browser and an echo bot</h2>
      ${Deck.arch({ chapter: 1, build: 1, turn: { at: 2, path: "a message: browser server browser | You said: **hi**" } })}`,
  });

  Deck.add({
    id: "ch1-setup", section: "primer", kind: "head c1",
    notes: [
      `Install BAML. On macOS that's Homebrew. On Windows or Linux, follow ba.ml/quickstart (the link at the bottom), or ask your coding agent. Check you have <code>baml-cli 0.28.0</code>. Guide: ${g("verify-setup")}.`,
      "Log in to Boundary Cloud. It opens a browser. The free tier is plenty, no credit card.",
      "Clone the repo, <code>github.com/BoundaryML/agent-workshop</code> (the link at the bottom), and check out the first tag. Every step is a git tag: fall behind, check out the next one.",
      "Install the BAML skill, so your coding agent writes BAML that matches the toolchain you have.",
      "Check the Boundary Cloud project exists and matches <code>[boundary] project</code> in <code>baml.toml</code>. A new one may get a suffix, like <code>agent-workshop-1</code>.",
      "Start the server. When you see <code>Listening</code>, open <code>http://127.0.0.1:4321</code>. Stuck on a name? <code>baml describe &lt;name&gt;</code> works for anything.",
    ],
    html: `${css}<div class="kicker">Chapter 1</div><h2>Check your setup</h2>
      ${Deck.term("setup", [
        "$ brew install baml",
        "# Windows or Linux: see ba.ml/quickstart",
        "$ baml --version",
        "baml wrapper 0.4.0",
        "baml-cli 0.28.0",
        [1, "$ baml cloud auth login"],
        [1, "# opens your browser to log in or sign up"],
        [2, "$ git clone https://github.com/BoundaryML/agent-workshop && cd agent-workshop"],
        [2, "$ git checkout step-1"],
        [3, "$ baml agent install"],
        [3, "# writes .claude/skills/baml-core/ and .agents/skills/baml-core/"],
        [4, "$ baml cloud projects list --org <your-org>"],
        [5, "$ baml run main"],
        [5, "[INFO] Listening on http://127.0.0.1:4321"],
      ], { size: 27, style: "left:140px;top:290px;width:1640px" })}
      <a class="src" style="left:140px;top:1000px" href="https://ba.ml/quickstart" target="_blank">ba.ml/quickstart ↗</a>
      <a class="src" style="left:520px;top:1000px" href="https://github.com/BoundaryML/agent-workshop" target="_blank">github.com/BoundaryML/agent-workshop ↗</a>`,
  });

  Deck.prompt(1, {
    text: "hi",
    look: "Open <code>http://127.0.0.1:4321</code>. It should echo: <code>You said: **hi**</code>",
    notes: [`Open the UI and say hi. The step 1 bot only echoes, so you should get <code>You said: **hi**</code> back. If you do, your setup works. Guide: ${g("verify-setup")}.`],
  });

  Deck.add({
    id: "ch1-server", section: "primer", kind: "head c1",
    notes: [
      `How the echo works. <code>POST /api/chat</code> returns a streaming response straight away. Guide: ${g("serve-ui")}.`,
      "A spawned task writes the events into it, one <code>data:</code> line each. Writes must happen after the handler returns, which is why it's a <code>spawn</code>.",
      "Here it is with curl: a status event, then the reply. Each event is a class in <code>baml_src/events.baml</code> with a <code>kind</code> field.",
    ],
    html: `${css}<div class="kicker">Chapter 1</div><h2>How the echo works</h2>
      ${Deck.code("c1-serve-chat", { file: "baml_src/server/server.baml", size: 20, style: "left:140px;top:290px;width:1000px",
        lineAttrs: { 3: 'data-on="1:hl"', ...Object.fromEntries([8, 9, 10, 11, 12, 13, 14].map((n) => [n, 'data-on="1:hl"'])) } })}
      <div data-at="2">${Deck.term("step-1", [
        `$ curl -N -X POST localhost:4321/api/chat -d '{"chat_id": "a", "message": "hi"}'`,
        `data: {"kind":"status","text":"thinking"}`,
        "",
        `data: {"kind":"reply","text":"You said: **hi**"}`,
      ], { size: 20, style: "left:1180px;top:290px;width:600px" })}</div>
      ${Deck.promptCorner("hi")}`,
  });

  Deck.checkpoint(1, "A browser talks to one BAML process.", [
    `Everyone should have the echo bot answering on port 4321. If not, put a hand up now: everything after this builds on it. (Note: Chapter 2 in the guide is the dynamic compilation walkthrough we covered in Act 4, ${g("dynamic-compilation")}; we'll wire it up in Chapter 5.)`,
  ], { sub: "Everyone echoing?" });

  // =====================================================================================
  // Chapter 3: A first agent (step-2, step-3)
  // =====================================================================================
  const P3 = "What are the top 3 stories on Hacker News right now?";

  Deck.chapter(3, [
    `Two git tags in this chapter: a model that replies, then one tool. Guide: ${g("build-chat")}.`,
  ]);
  Deck.problem(3, "It only echoes you back.", [
    "The server works, but there's no model behind it yet. Let's give it one, and then give the model a way to look things up.",
  ]);

  Deck.add({
    id: "ch3-arch", section: "loop", kind: "head c1",
    notes: [
      "Before: a browser and a server that echoes.",
      "After: a model behind the server, and one HTTP tool that can reach public APIs: Hacker News, PokeAPI.",
      `One question, all the way through. There's no loop box: <code>tools:</code> runs the loop for us, inside the AI function. Guide: ${g("http-tool")}.`,
    ],
    html: `${css}<div class="kicker">Chapter 3</div><h2>Add a model and one tool</h2>${Deck.arch({ chapter: 3, build: 1, turn: 2 })}`,
  });

  // ---- the guide's "An agent is just a while loop" (#loop), redrawn at slide scale and animated
  const LS = 2.2, LX = 190, LY = 300;
  const tp = (d) => { let i = 0; return d.replace(/-?\d+(\.\d+)?/g, (n) => (i++ % 2 === 0 ? LX + LS * n : LY + LS * n).toFixed(1)); };
  const LEDGES = [
    "M 95 120 C 95 75 150 50 226 50",
    "M 360 80 C 360 112 470 100 512 120",
    "M 515 180 C 515 232 460 250 384 250",
    "M 228 250 C 150 250 95 232 95 182",
    "M 382 40 L 536 40",
  ].map(tp);
  const LNODES = [
    ["history", "history", "Turn[]", 20, 122, 150],
    ["model", "ask the model", "NextStep(history)", 230, 22, 150],
    ["tool", "run the tool", "http_request", 440, 122, 150],
    ["result", "add the result", "history.push(...)", 230, 222, 150],
    ["reply", "reply", "ends the turn", 540, 12, 140],
  ];
  // the end state of each step: model calls so far, loop edges drawn, reply reached
  const LEND = [{ n: 0 }, { n: 1, loop: 1 }, { n: 4, loop: 1 }, { n: 5, loop: 1, reply: 1 }];
  const loopAnim = (() => {
    let timers = [], last = -1;
    return (el, k) => {
      if (k === last) return;
      timers.forEach(clearTimeout); timers = [];
      const pk = el.querySelector(".lpk"), cnt = el.querySelector(".lcnt b");
      const nodes = Object.fromEntries([...el.querySelectorAll(".lnode")].map((n) => [n.dataset.k, n]));
      const edges = [...el.querySelectorAll(".ledge")];
      const hot = (key) => Object.entries(nodes).forEach(([kk, n]) => n.classList.toggle("hot", kk === key));
      const end = (s) => {
        const st = LEND[s];
        cnt.textContent = st.n;
        edges.forEach((e, i) => e.classList.toggle("on", i < 4 ? !!st.loop : !!st.reply));
        nodes.reply.classList.toggle("new", !!st.reply);
        hot(null);
        pk.getAnimations().forEach((a) => a.cancel());
        pk.style.opacity = 0;
      };
      const back = k < last || last === -1 && k > 1;
      last = k;
      if (back || k === 0) { end(k); return; }
      end(k - 1);
      let t = 250, n = LEND[k - 1].n;
      const at = (fn) => timers.push(setTimeout(fn, t));
      const hop = (i, to, ms) => {
        at(() => {
          pk.style.offsetPath = `path("${LEDGES[i]}")`;
          pk.style.opacity = 1;
          pk.animate([{ offsetDistance: "0%" }, { offsetDistance: "100%" }], { duration: ms, easing: "cubic-bezier(.4,0,.2,1)", fill: "forwards" });
          edges[i].classList.add("on");
        });
        t += ms;
        at(() => {
          hot(to);
          if (to === "model") cnt.textContent = ++n;
          if (to === "reply") { nodes.reply.classList.add("new"); pk.style.opacity = 0; }
        });
        t += 120;
      };
      const pass = (ms) => { hop(0, "model", ms); hop(1, "tool", ms); hop(2, "result", ms); hop(3, "history", ms); };
      if (k === 1) pass(520);
      if (k === 2) { pass(260); pass(260); pass(260); }
      if (k === 3) { hop(0, "model", 520); hop(4, "reply", 520); at(() => hot("reply")); }
    };
  })();
  Deck.add({
    id: "ch3-loop", section: "loop", kind: "head c1 c1loop",
    notes: [
      `Before we write one, the whole idea. Ask the model what to do next. If it wants a tool, run the tool, add the result to the history, and ask again. Stop when it replies. Guide: ${g("what-is-an-agent")}.`,
      "One pass: the model sees the history and asks for an HTTP request. We run it and push the result.",
      "And again, and again. Every pass is one more model call, and the history keeps growing.",
      "Then it replies, and the turn ends. This is a real step 4 run: four HTTP requests, then a reply. Five model calls for one answer.",
    ],
    onStep: loopAnim,
    html: `${css}<style>
        .c1loop .lfig{position:absolute;left:140px;top:290px;width:1640px;height:700px}
        .c1loop .lnode{position:absolute;display:flex;flex-direction:column;justify-content:center;align-items:center;text-align:center;padding:0 12px}
        .c1loop .lnode b{font-size:31px}
        .c1loop .lnode small{font-size:21px;margin-top:4px}
        .c1loop .lnode[data-k=reply]{border-style:dashed}
        .c1loop .lnode.new{border-style:solid}
        .c1loop .lnode.new small{color:var(--lime-t)}
        .c1loop svg.edges .ledge{stroke-width:3px;marker-end:url(#c1-ah)}
        .c1loop svg.edges .ledge.on{stroke:var(--ink);marker-end:url(#c1-ah-on)}
        .c1loop svg.edges text{font:400 24px var(--sans);fill:var(--muted)}
        .c1loop .lpk{position:absolute;left:0;top:0;width:24px;height:24px;border-radius:50%;background:var(--accent);box-shadow:0 0 0 7px var(--accent-soft);opacity:0;offset-rotate:0deg;pointer-events:none;z-index:2}
        .c1loop .lcnt{position:absolute;left:${LX + LS * 230}px;top:${LY + LS * 120}px;width:${LS * 150}px;text-align:center}
        .c1loop .lcnt b{display:block;font:500 92px/1 var(--sans);color:var(--ink);font-variant-numeric:tabular-nums}
        .c1loop .lcnt span{font:500 18px/1 var(--sans);letter-spacing:.08em;text-transform:uppercase;color:var(--faint)}
      </style>
      <div class="kicker">Chapter 3</div><h2>An agent is just a while loop</h2>
      <div class="panel lfig"></div>
      <svg class="edges" viewBox="0 0 1920 1080">
        <defs>
          <marker id="c1-ah" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="5" markerHeight="5" orient="auto"><path d="M1 1 L9 5 L1 9" fill="none" stroke="#BDBDBB" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></marker>
          <marker id="c1-ah-on" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="5" markerHeight="5" orient="auto"><path d="M1 1 L9 5 L1 9" fill="none" stroke="#1E1E1E" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></marker>
        </defs>
        ${LEDGES.map((d) => `<path class="ledge" d="${d}"/>`).join("")}
        <text x="${LX + LS * 458}" y="${LY + LS * 32}" text-anchor="middle">reply</text>
        <text x="${LX + LS * 503}" y="${LY + LS * 98}" text-anchor="start">tool call</text>
      </svg>
      ${LNODES.map(([k, t, s, x, y, w]) => `<div class="node lnode" data-k="${k}" style="left:${LX + LS * x}px;top:${LY + LS * y}px;width:${LS * w}px;height:${LS * 56}px"><b>${t}</b><small>${s}</small></div>`).join("")}
      <div class="lcnt"><b>0</b><span>model calls</span></div>
      <div class="lpk"></div>`,
  });

  Deck.add({
    id: "ch3-ai", section: "loop", kind: "head c1",
    notes: [
      `First tag: <code>step-2</code>. An AI function has a typed signature, a client and a prompt. Its return type is the schema the model has to fill. Guide: ${g("ai-function")}.`,
      "<code>F@spec(args)</code> gives you the call without running it. Here's the prompt: <code>ctx.output_format()</code> turned the <code>Party</code> class into a schema, and the <code>@description</code> became a comment.",
      `Now call it for real. A typed value comes back, two <code>CaughtPokemon</code>. The client is one constant: <code>Model</code> is Claude Code, so no API key. Swap it for an Anthropic or OpenAI client if you have a key. Guide: ${g("client")}.`,
    ],
    html: `${css}<div class="kicker">Chapter 3</div><h2>An AI function returns a type</h2>
      ${Deck.code("c1-extract-pokemon", { file: "baml_src/demos/ai_functions.baml", hl: "11,12,15", size: 21, style: "left:140px;top:280px;width:840px" })}
      ${Deck.checkout(3, [
        [1, "$ baml run -e 'ExtractPokemon@spec(\"a level 5 eevee\").prompt()'"],
        ...["[system]", "Extract every pokemon mentioned.", "Answer in JSON using this schema:", "{", "  pokemon: [", "    {",
          "      /// lowercase species name", "      species: string,", "      level: int,", "      shiny: bool,", "    }", "  ],", "}", "", "a level 5 eevee"].map((l) => [1, l]),
        [2, "$ baml run -e 'ExtractPokemon(\"I caught a level 12 pikachu and a shiny level 30 gyarados\")'"],
        [2, 'user.Party {pokemon: [user.CaughtPokemon {species: "pikachu", level: 12, shiny: false}, user.CaughtPokemon {species: "gyarados", level: 30, shiny: true}]}'],
      ], { tag: "step-2", size: 17, style: "left:1010px;top:280px;width:770px" })}`,
  });

  Deck.add({
    id: "ch3-tools", section: "loop", kind: "head c1",
    notes: [
      `Second tag: <code>step-3</code>. Rather than a tool per API, one general HTTP tool, and the model figures out the rest. The <code>///</code> comment is the description the model sees. Long bodies get clipped at 20,000 characters. Guide: ${g("http-tool")}.`,
      "Now add <code>tools:</code> to the AI function. That one line turns it into an agent: BAML runs the loop for us, and the model can call tools as many times as it likes before it answers. <code>ai.Agent.new(...)</code> in <code>chat.baml</code> forwards each tool event to the UI.",
    ],
    html: `${css}<div class="kicker">Chapter 3</div><h2>One line makes it an agent</h2>
      <div data-until="0">${Deck.code("c1-http-request", { file: "baml_src/tools/http.baml", hl: "1", size: 22, style: "left:140px;top:290px;width:1640px" })}</div>
      <div data-at="1">${Deck.code("c1-chat-tools", { file: "baml_src/chat_prompt.baml", hl: "3", size: 21, style: "left:140px;top:290px;width:1300px" })}</div>`,
  });

  Deck.add({
    id: "ch3-run", section: "loop", kind: "head c1",
    notes: [`Check out <code>step-3</code> and restart the server. Then open <code>http://127.0.0.1:4321</code> again.`],
    html: `${css}<div class="kicker">Chapter 3</div><h2>Check out, run</h2>${Deck.checkout(3, ["$ baml run main", "[INFO] Listening on http://127.0.0.1:4321"])}`,
  });

  Deck.prompt(3, {
    text: P3,
    look: "It should call <code>http_request</code> four times, then reply.",
    notes: [`Read it out, give people time to paste it. Watch the tool events stream into the chat. Guide: ${g("http-tool")}.`],
  });

  // ---- the guide's step-3 transcript, replayed beside the architecture
  const HN = "https://hacker-news.firebaseio.com/v0";
  const IDS = ["50800677", "50803268", "50798828"];
  const BODIES = [
    `{"status":200,"body":"{\\"by\\":\\"acossta\\",\\"descendants\\":103,\\"id\\":50800677,..."}`,
    `{"status":200,"body":"{\\"by\\":\\"wglb\\",\\"descendants\\":39,\\"id\\":50803268,..."}`,
    `{"status":200,"body":"{\\"by\\":\\"susam\\",\\"descendants\\":86,\\"id\\":50798828,..."}`,
  ];
  const ex = (s) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;");
  Deck.add({
    id: "ch3-watch", section: "loop", kind: "head c1 c1watch",
    notes: [
      `What you should see, from a real <code>step-3</code> run. Guide: ${g("http-tool")}.`,
      "The question goes from the browser to the server, and the AI function sends it to the model.",
      "The model asks for the top stories list. Nobody told it the Hacker News API: it knew it from training.",
      "The result is a list of ids, back into the model's context.",
      "Three item requests, in parallel.",
      "Three results, each a JSON body, all into the context.",
      "Then it answers. Four HTTP requests, and the loop ran inside <code>tools:</code>, where we can't see it or stop it. That's next.",
    ],
    html: `${css}<style>
        .c1watch .wl{position:absolute;left:140px;top:270px;width:1640px;display:flex;flex-direction:column;gap:16px}
        .c1watch .m{transition:opacity .45s var(--ease),transform .45s var(--ease)}
        .c1watch .m.user{align-self:flex-end;max-width:92%;background:var(--blue);color:var(--blue-t);padding:12px 22px;border-radius:22px 22px 6px 22px;font:400 28px/1.4 var(--sans)}
        .c1watch .m.card{border:2px solid var(--rule);border-radius:12px;padding:12px 18px;background:var(--raised);font:400 21px/1.45 var(--mono);color:var(--body);overflow-wrap:anywhere}
        .c1watch .m.card .r{color:var(--muted);transition:opacity .45s var(--ease)}
        .c1watch .m.card i{font:500 17px/1 var(--sans);font-style:normal;letter-spacing:.06em;text-transform:uppercase;color:var(--faint);margin-right:8px}
        .c1watch .m.reply{font:400 28px/1.4 var(--sans);color:var(--ink)}
      </style>
      <div class="kicker">Chapter 3</div><h2>Four requests, then a reply</h2>
      <div class="wl">
        <div class="m user" data-at="1">${P3}</div>
        <div class="m card" data-at="2"><div><i>tool_call</i>http_request {"url": "${HN}/topstories.json"}</div>
          <div class="r" data-at="3"><i>tool_result</i>{"status":200,"body":"[50800677,50803268,50798828,50803387,..."}</div></div>
        <div class="m card" data-at="4">${IDS.map((id) => `<div><i>tool_call</i>http_request {"url": "${HN}/item/${id}.json"}</div>`).join("")}
          ${BODIES.map((b) => `<div class="r" data-at="5"><i>tool_result</i>${ex(b)}</div>`).join("")}</div>
        <div class="m reply" data-at="6">Top 3 on Hacker News right now: ...</div>
      </div>
      ${Deck.promptCorner(P3)}`,
  });

  Deck.checkpoint(3, "It calls tools—inside a black box.", [
    `Checkpoint, steps 1 to 3. A BAML HTTP server streams events to a browser. An AI function returns a typed value, and you can see its prompt. <code>tools:</code> turns an AI function into an agent with no loop code. Guide: ${g("build-chat")}.`,
  ]);

  // =====================================================================================
  // Chapter 4: Our own loop (step-4)
  // =====================================================================================
  const P4 = "Compare pikachu and charizard: types and base stats.";

  Deck.chapter(4, [`We write the loop from 3.2 ourselves. Guide: ${g("build-agent")}.`]);
  Deck.problem(4, "We can't see, stop or change each step.", [
    "Built-in agent mode runs the tools in a loop inside the AI function. We can't see each step, stop it, or change what happens between steps, and every later chapter needs exactly that.",
  ]);

  Deck.add({
    id: "ch4-arch", section: "loop", kind: "head c1",
    notes: [
      "Before: the server hands the question to an AI function, and the loop is hidden inside it.",
      "After: an agent loop of our own. The model is outlined: it now picks one action at a time.",
      `One turn: the loop asks the model, runs what it picked, and goes again until the model replies. Guide: ${g("agent-loop")}.`,
    ],
    html: `${css}<div class="kicker">Chapter 4</div><h2>Pull the loop into our code</h2>${Deck.arch({ chapter: 4, build: 1, turn: 2 })}`,
  });

  Deck.add({
    id: "ch4-union", section: "loop", kind: "head c1 split c1narrow",
    notes: [
      `The trick: make the model's output a union. Each member is one thing it can do, so the union is the menu. Guide: ${g("agent-loop")}.`,
      "<code>type Action = HttpRequest | Reply</code>. The <code>kind</code> literal tells them apart.",
      "<code>NextStep</code> returns a <code>Step</code>, a class with one field, <code>action: Action</code>, because the Claude Code client only accepts an object at the root.",
    ],
    html: `${css}<div class="kicker">Chapter 4</div><h2>The model picks from a menu</h2>
      ${Deck.code("c1-action-union", { file: "baml_src/agent/agent_prompt.baml", size: 21, style: "left:700px;top:110px;width:1080px",
        lineAttrs: { 14: 'data-on="1:hl"', 16: 'data-on="2:hl"' } })}`,
  });

  Deck.add({
    id: "ch4-loop", section: "loop", kind: "head c1 split",
    notes: [
      "And the loop. Compare it with the diagram from chapter 3.",
      "Ask: one model call, and push the action onto the history.",
      "Check which action came back. A reply ends the turn.",
      `An HTTP request: run it, and push the result. Then around again, up to <code>MAX_STEPS</code>. <code>Turn</code> is <code>UserTurn | ActionTurn | ResultTurn</code>. Guide: ${g("agent-loop")}.`,
    ],
    html: `${css}<div class="kicker">Chapter 4</div><h2>Ask, act, repeat—in our code</h2>
      ${Deck.code("c1-run-agent", { file: "baml_src/agent/agent.baml", size: 20, style: "left:820px;top:110px;width:960px",
        lineAttrs: { 3: 'data-on="1:hl"', 5: 'data-on="1-1:hl"', 6: 'data-on="1-1:hl"', 7: 'data-on="2-2:hl"', 8: 'data-on="2-2:hl"', 9: 'data-on="2-2:hl"',
          11: 'data-on="3-3:hl"', 12: 'data-on="3-3:hl"', 18: 'data-on="3-3:hl"' } })}`,
  });

  Deck.add({
    id: "ch4-run", section: "loop", kind: "head c1",
    notes: ["Check out <code>step-4</code> and restart the server."],
    html: `${css}<div class="kicker">Chapter 4</div><h2>Check out, run</h2>${Deck.checkout(4, ["$ baml run main", "[INFO] Listening on http://127.0.0.1:4321"])}`,
  });

  Deck.prompt(4, {
    text: P4,
    look: "Watch the history: one HTTP request per model call.",
    notes: [`Same kind of question, a harder API. Paste it and watch each action and result arrive. Guide: ${g("history")}.`],
  });

  // ---- the guide's history tape (#tape), from a real step 4 run
  const TAPE = [
    ["u", "user", P4, 1],
    ["a", "action", "http_request GET pokeapi.co/api/v2/pokemon/pikachu", 2],
    ["r", "result", `HTTP 200 {"id":25,"name":"pikachu",... [truncated: showing 20000 of 350806 characters]`, 2],
    ["a", "action", "http_request POST beta.pokeapi.co/graphql/v1beta", 3],
    ["r err", "result", "HTTP 522 error code: 522", 3],
    ["a", "action", "http_request POST beta.pokeapi.co/graphql/v1beta", 4],
    ["r err", "result", "HTTP 522 error code: 522", 4],
    ["a", "action", "http_request GET play.pokemonshowdown.com/data/pokedex.json", 5],
    ["r", "result", `HTTP 200 {"bulbasaur":{"num":1,... [truncated]`, 5],
    ["f", "reply", "## Pikachu vs. Charizard | | Pikachu | Charizard | ...", 6],
  ];
  const TCALLS = [0, 0, 1, 2, 3, 4, 5];
  Deck.add({
    id: "ch4-tape", section: "loop", kind: "head c1 c1tape",
    notes: [
      `What you should see, from a real step 4 run. This is the <code>history</code> array. Every model call reads all the turns above it. Guide: ${g("history")}.`,
      "Your question is the first turn.",
      "First model call: fetch pikachu from PokeAPI. The body is 350 KB, so it's cut to 20,000 characters. Not enough.",
      "Second call: it goes looking for another source, PokeAPI's GraphQL beta. Server error, 522.",
      "Third call: it tries again. 522 again.",
      "Fourth call: a different source altogether, Pokémon Showdown's pokedex.",
      "Fifth call: the reply. It works, but each request cost a whole model call, and every raw body landed in the prompt. Can we do better?",
    ],
    onStep: (el, k) => { el.querySelector(".tcnt b").textContent = TCALLS[k]; },
    html: `${css}<style>
        .c1tape .tape{position:absolute;left:140px;top:266px;width:1640px;padding:22px 28px}
        .c1tape .th{display:flex;justify-content:space-between;align-items:baseline;margin-bottom:14px}
        .c1tape .tcnt{font:500 18px/1 var(--sans);letter-spacing:.08em;text-transform:uppercase;color:var(--faint)}
        .c1tape .tcnt b{font:500 40px/1 var(--sans);color:var(--ink);letter-spacing:0;margin-left:12px;font-variant-numeric:tabular-nums}
        .c1tape ol{list-style:none;margin:0;padding:0;display:flex;flex-direction:column;gap:6px}
        .c1tape li{display:flex;align-items:center;gap:18px;border:2px solid var(--rule);border-radius:10px;background:var(--bg);padding:5px 14px}
        .c1tape li b{flex:none;width:96px;text-align:center;font:500 16px/28px var(--sans);letter-spacing:.06em;text-transform:uppercase;border-radius:999px;background:var(--raised);color:var(--muted)}
        .c1tape li span{font:400 20px/1.35 var(--mono);color:var(--body);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
        .c1tape li.u{background:var(--blue);border-color:var(--blue-b)}
        .c1tape li.u b{background:var(--bg);color:var(--blue-t)}.c1tape li.u span{color:var(--blue-t)}
        .c1tape li.a{border-color:var(--node)}
        .c1tape li.a b{background:var(--accent-soft);color:var(--accent)}
        .c1tape li.r{background:var(--panel)}
        .c1tape li.r span{color:var(--muted)}
        .c1tape li.err span{color:var(--bad)}
        .c1tape li.f{background:var(--lime);border-color:var(--lime-b)}
        .c1tape li.f b{background:var(--bg);color:var(--lime-t)}.c1tape li.f span{color:var(--lime-t)}
      </style>
      <div class="kicker">Chapter 4</div><h2>Watch the history grow</h2>
      <div class="panel tape">
        <div class="th"><span class="lbl">history: Turn[]</span><span class="tcnt">model calls<b>0</b></span></div>
        <ol>${TAPE.map(([c, r, t, at]) => `<li class="${c}" data-at="${at}"><b>${r}</b><span>${ex(t)}</span></li>`).join("")}</ol>
      </div>
      ${Deck.promptCorner(P4)}`,
  });

  Deck.checkpoint(4, "It works. It's also slow.", [
    `Now every step goes through our code. We can see it, stop it, change it. That's what every later chapter hooks into. But look at that tape: four requests, five model calls. Guide: ${g("history")}.`,
  ]);

  // =====================================================================================
  // Chapter 5: Make it dynamic: code mode (step-5)
  // =====================================================================================
  Deck.chapter(5, [`The model stops asking for one request at a time and writes a program instead. Guide: ${g("code-mode")}.`]);
  Deck.problem(5, "Every HTTP request costs a whole model call.", [
    "The Pokémon question in chapter 4 took four requests, so four model calls of about five seconds each, and every response went back into the history.",
  ]);

  Deck.add({
    id: "ch5-arch", section: "loop", kind: "head c1",
    notes: [
      "Before: our loop, the model, one HTTP request per step.",
      "After: a sandbox. It compiles the model's code at runtime, with our own program mounted as <code>host</code>, and runs it.",
      `One turn: the loop asks the model, the model writes a program, the sandbox runs it, and the program makes many calls. Guide: ${g("return-code")}.`,
    ],
    html: `${css}<div class="kicker">Chapter 5</div><h2>Give the code somewhere to run</h2>${Deck.arch({ chapter: 5, build: 1, turn: 2 })}`,
  });

  Deck.add({
    id: "ch5-runcode", section: "loop", kind: "head c1 split",
    notes: [
      `Instead of one HTTP request, the model returns a whole program, as a string. Guide: ${g("return-code")}.`,
      "And the menu changes: <code>RunCode | Reply</code>. No more <code>HttpRequest</code>. The program does the requests.",
    ],
    html: `${css}<div class="kicker">Chapter 5</div><h2>Return code, not a request</h2>
      ${Deck.code("c1-run-code-class", { file: "baml_src/agent/agent_prompt.baml", size: 27, style: "left:140px;top:350px;width:1640px",
        lineAttrs: { 4: 'data-on="0:hl"', 7: 'data-on="1:hl"' } })}`,
  });

  const SB_HL = (ranges) => Object.fromEntries(ranges.flatMap(([at, lines]) => lines.map((n) => [n, `data-on="${at}-${at}:hl"`])));
  Deck.add({
    id: "ch5-sandbox", section: "loop", kind: "head c1 split c1narrow",
    notes: [
      `Somewhere for that code to run. Guide: ${g("return-code")}.`,
      "Compile the string, with our program mounted as <code>host</code>, so the model's code can call every function we've written. A compile error comes straight out, and we render it as <code>file:line: message</code> for the model.",
      "Look up <code>run()</code>, the entry point the prompt asks for. No <code>run</code>, and the model is told exactly what's missing.",
      "Run it on its own task. <code>reflect.call_any</code> calls a function value with named arguments in a map. The result goes back as JSON.",
    ],
    html: `${css}<div class="kicker">Chapter 5</div><h2>Compile it, then run it</h2>
      ${Deck.code("c1-sandbox", { file: "baml_src/agent/sandbox.baml", size: 18, style: "left:670px;top:110px;width:1110px",
        lineAttrs: SB_HL([[1, [2, 3, 4, 5, 6, 7]], [2, [8, 9]], [3, [10, 18]]]) })}`,
  });

  Deck.problem(5, "What if the code never finishes?", [
    `The model's code can loop forever, or call an API that never answers. Then <code>run_code</code> never returns, the turn never ends, and the chat spins. Guide: ${g("timeouts")}.`,
  ], { id: "ch5-problem-2" });

  Deck.add({
    id: "ch5-watchdog", section: "loop", kind: "head c1 split c1narrow",
    notes: [
      `BAML has cancellation built in. Every <code>spawn</code> returns a future. Guide: ${g("timeouts")}.`,
      "A second task, the watchdog, sleeps 30 seconds, then cancels the first. <code>task.cancel()</code> fires its cancel token: the task panics with <code>baml.panics.Cancelled</code> at its next <code>await</code> or I/O call, and so does everything it spawned.",
      "<code>defer</code> cancels the watchdog whichever way we leave: a result, a panic or a timeout.",
    ],
    html: `${css}<div class="kicker">Chapter 5</div><h2>Cancel it after 30 seconds</h2>
      ${Deck.code("c1-sandbox", { file: "baml_src/agent/sandbox.baml", size: 18, style: "left:670px;top:110px;width:1110px",
        lineAttrs: { ...Object.fromEntries([1, 2, 3, 4, 5, 6, 7, 8, 9].map((n) => [n, 'data-on="0:dim"'])), ...SB_HL([[0, [10]], [1, [11, 12, 13, 14]], [2, [15, 16, 17]]]) } })}`,
  });

  Deck.add({
    id: "ch5-timeout", section: "loop", kind: "head c1 split c1narrow",
    notes: [
      `The same machinery comes in other shapes. <code>baml.future.with_timeout(limit, () -> { ... })</code> runs a body under a deadline and throws <code>baml.errors.Timeout</code>. Also: <code>spawn with token</code>, <code>spawn with baml.spawn.Root.new()</code>, <code>baml.future.race</code>. Guide: ${g("timeouts")}.`,
      "A 10 second sleep under a 1 second deadline: caught after one second.",
      "One caution: cancellation lands at checkpoints. <code>while (true) { i += 1; }</code> under the same one-second timeout kept running. Agent code is almost all I/O, so this rarely bites, but it's why we'd also want a limit outside the process.",
    ],
    html: `${css}<div class="kicker">Chapter 5</div><h2>Or just use <code>with_timeout</code></h2>
      ${Deck.code("c1-timeout-test", { file: "timeout_test.baml", hl: "7", size: 17, style: "left:670px;top:110px;width:1110px" })}
      <div data-at="1">${Deck.term("with_timeout around a 10 second sleep", [
        "$ baml run -e 't_timeout_sleep()'",
        `"caught: Timeout { message: \\"operation timed out after 1000ms\\", duration: Duration { _nanoseconds: 1000000000 }, timeout_type: \\"limit\\" }"`,
      ], { size: 20, style: "left:670px;top:470px;width:1110px" })}</div>
      <div class="cap" data-at="2" style="left:670px;top:700px;width:1110px">Pure computation has no checkpoint: <code>while (true) { i += 1; }</code> keeps running.</div>`,
  });

  // ---- the guide's "every way a model-written program can end" (#seq-run): two of its cases
  const SL = [330, 750, 1170, 1590];
  const SROWS = [
    // [kind, from, to, label, at, until, slot]
    ["go", 0, 1, "<code>run_code(source)</code>", 1, null, 0],
    ["go", 1, 2, `<code>create_baml_program({ "run.baml": source })</code>`, 2, null, 1],
    ["back", 2, 1, "program", 3, null, 2],
    ["self", 1, 1, `<code>find_function("root.run")</code>`, 4, null, 3],
    ["go", 1, 3, "<code>spawn { call_any(run, {}) }</code>", 5, null, 4],
    ["back", 3, 1, "<code>[1, 2, 3]</code>", 6, 7, 5],
    ["back", 1, 0, `<code>"[1,2,3]"</code>`, 7, 7, 6],
    ["go", 1, 3, "<code>task.cancel()</code>", 8, null, 5],
    ["back", 3, 1, "<code>Cancelled</code>", 9, null, 6],
    ["back", 1, 0, "<code>timed out after 30s</code>", 10, null, 7],
  ];
  const sy = (slot) => 470 + slot * 66 + (slot >= 5 ? 30 : 0);
  const vis = (at, until) => `data-at="${at}" ${until !== null ? `data-until="${until}"` : ""}`;
  const seqSvg = SROWS.map(([kind, a, b, , at, until, slot]) => {
    const y = sy(slot), cur = `data-on="${at}-${at}:cur"`;
    if (kind === "self") {
      const x = SL[a];
      return `<path class="m" d="M${x} ${y - 14} h44 a14 14 0 0 1 14 14 v6 a14 14 0 0 1 -14 14 h-40" marker-end="url(#c1-sq)" ${vis(at, until)} ${cur}/>`;
    }
    const dir = b > a ? 1 : -1;
    return `<line class="m ${kind}" x1="${SL[a] + dir * 6}" y1="${y}" x2="${SL[b] - dir * 10}" y2="${y}" marker-end="url(#c1-sq)" ${vis(at, until)} ${cur}/>`;
  }).join("");
  const seqLbl = SROWS.map(([kind, a, b, t, at, until, slot]) => {
    const y = sy(slot), cur = `data-on="${at}-${at}:cur"`;
    if (kind === "self") return `<div class="ml self" style="left:${SL[a] + 76}px;top:${y - 19}px" ${vis(at, until)} ${cur}>${t}</div>`;
    const l = Math.min(SL[a], SL[b]), w = Math.abs(SL[b] - SL[a]);
    return `<div class="ml" style="left:${l}px;width:${w}px;top:${y - 42}px" ${vis(at, until)} ${cur}>${t}</div>`;
  }).join("");
  Deck.add({
    id: "ch5-ends", section: "loop", kind: "head c1 c1seq",
    notes: [
      `Every way a model-written program can end. These are the real messages from <code>sandbox.baml</code>; the model reads them and tries again. Two cases here; the guide has all five, including compile errors and panics. Guide: ${g("timeouts")}.`,
      "The model's program arrives as a string.",
      "Compile it, with our program mounted as <code>host</code>.",
      "It compiles: we get the new program back.",
      "Look up <code>run()</code>, the entry point the prompt asks for.",
      "Run it on its own task. A second task sleeps 30 seconds and then cancels it.",
      "Valid code: it returns normally.",
      "The result goes back to the model as JSON.",
      "Now code that runs forever. 30 seconds pass. The watchdog cancels the task.",
      "The task panics with <code>baml.panics.Cancelled</code> at its next <code>await</code> or I/O call, and unwinds.",
      "The model is told it ran too long, and tries again. No crashed server, no spinning chat.",
    ],
    html: `${css}<style>
        .c1seq .cases{position:absolute;right:140px;top:200px;display:flex;gap:12px}
        .c1seq .cases .chip{transition:all .3s var(--ease)}
        .c1seq .cases .chip.cur{border-color:var(--accent);color:var(--accent);background:var(--accent-soft)}
        .c1seq .panel.fig{position:absolute;left:140px;top:280px;width:1640px;height:730px}
        .c1seq .head{position:absolute;top:300px;width:360px;height:92px;display:flex;flex-direction:column;justify-content:center;text-align:center;padding:0 16px}
        .c1seq .head b{font-size:27px}
        .c1seq .head small{font-size:19px;margin-top:2px}
        .c1seq svg.edges .life{stroke:var(--node);stroke-dasharray:3 9;stroke-width:2.4px}
        .c1seq svg.edges .m{stroke:var(--muted);stroke-width:2.6px}
        .c1seq svg.edges .m.back{stroke-dasharray:10 9}
        .c1seq svg.edges .m.cur{stroke:var(--accent);marker-end:url(#c1-sq-cur)}
        .c1seq .ml{position:absolute;display:flex;justify-content:center;font:400 22px/1.3 var(--sans);color:var(--body);white-space:nowrap}
        .c1seq .ml.self{justify-content:flex-start}
        .c1seq .ml code{font-size:19px;padding:3px 10px;border-radius:8px;background:var(--bg);border:1.6px solid var(--rule)}
        .c1seq .ml.cur{color:var(--ink);font-weight:500}
        .c1seq .ml.cur code{background:var(--accent-soft);color:var(--accent);border-color:var(--accent-b)}
        .c1seq .wd{position:absolute;left:${SL[1] - 150}px;top:${sy(4) + 30}px;width:300px;text-align:center}
        .c1seq .wd span{display:inline-block;font:500 20px/1 var(--sans);padding:8px 16px;border-radius:999px;background:var(--yellow);border:1.6px solid var(--yellow-b);color:var(--yellow-t)}
      </style>
      <div class="kicker">Chapter 5</div><h2>Two ways a run can end</h2>
      <div class="cases"><span class="chip" data-on="0-7:cur">valid code</span><span class="chip" data-on="8:cur">runs forever</span></div>
      <div class="panel fig"></div>
      <svg class="edges" viewBox="0 0 1920 1080">
        <defs><marker id="c1-sq" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="5" markerHeight="5" orient="auto"><path d="M0 0 L10 5 L0 10 z" style="fill:var(--muted);stroke:none"/></marker>
          <marker id="c1-sq-cur" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="5" markerHeight="5" orient="auto"><path d="M0 0 L10 5 L0 10 z" style="fill:var(--accent);stroke:none"/></marker></defs>
        ${SL.map((x) => `<line class="life" x1="${x}" y1="392" x2="${x}" y2="990"/>`).join("")}
        ${seqSvg}
      </svg>
      ${[["agent loop", ""], ["run_code", "sandbox.baml"], ["create_baml_program", ""], ["model's program", "run.baml"]]
        .map(([t, s], i) => `<div class="node head" style="left:${SL[i] - 180}px"><b>${t}</b>${s ? `<small>${s}</small>` : ""}</div>`).join("")}
      ${seqLbl}
      <div class="wd" data-at="8"><span>30 s later</span></div>`,
  });

  Deck.add({
    id: "ch5-run", section: "loop", kind: "head c1",
    notes: ["Check out <code>step-5</code> and restart the server."],
    html: `${css}<div class="kicker">Chapter 5</div><h2>Check out, run</h2>${Deck.checkout(5, ["$ baml run main", "[INFO] Listening on http://127.0.0.1:4321"])}`,
  });

  Deck.prompt(5, {
    text: P4,
    look: "Same question. It should write one <code>run_code</code> program, then reply.",
    notes: [`The same question as chapter 4, so we can compare. Guide: ${g("run-again")}.`],
  });

  Deck.add({
    id: "ch5-program", section: "loop", kind: "head c1",
    notes: [
      `What the model wrote in a real run, an excerpt. Guide: ${g("run-again")}.`,
      "It fetches both Pokémon in parallel: one <code>spawn</code> each, then <code>baml.future.all</code>.",
      "It decodes only the fields it declared, and returns something small: names, types, stats and a total. Only that goes into the history.",
    ],
    html: `${css}<div class="kicker">Chapter 5</div><h2>One program fetches both in parallel</h2>
      ${Deck.code("c1-model-run", { file: "run.baml, written by the model (excerpt)", size: 16, style: "left:140px;top:250px;width:1140px",
        lineAttrs: { 10: 'data-on="1:hl"', 11: 'data-on="1:hl"', 13: 'data-on="2:hl"' } })}
      ${Deck.promptCorner(P4)}`,
  });

  // ---- the guide's side-by-side (#lanes): two real runs of the same question
  const U = 142, TX = 340;
  const blk = (s, e, t, cls = "") => `<span class="blk ${cls}" style="left:${s * U}px;width:${(e - s) * U - 8}px;--d:${s * 260}ms">${t}</span>`;
  const lane = (lbl, blocks) => `<div class="ln"><span class="lbl">${lbl}</span><div class="trk">${blocks}</div></div>`;
  Deck.add({
    id: "ch5-lanes", section: "loop", kind: "head c1 c1lanes",
    notes: [
      `Two real runs of the same question, side by side. Each block is one step; widths are not measured times. Guide: ${g("run-again")}.`,
      "Step 4: five model calls. Four requests, one at a time: a 350 KB body cut to 20 KB, two server errors, then another source. Every raw body goes into the prompt.",
      "Step 5: two model calls. Two requests in parallel. Only the decoded stats go into the prompt. That's code mode.",
    ],
    html: `${css}<style>
        .c1lanes .lp{position:absolute;left:140px;width:1640px;padding:22px 28px}
        .c1lanes .lh{display:flex;justify-content:space-between;align-items:baseline;margin-bottom:16px}
        .c1lanes .lh b{font:500 30px/1.2 var(--sans);color:var(--ink)}
        .c1lanes .lh .n{font:500 36px/1 var(--sans);color:var(--ink);font-variant-numeric:tabular-nums;opacity:0;transition:opacity .4s var(--ease) 1.8s}
        .c1lanes .lp.play .lh .n{opacity:1}
        .c1lanes .ln{display:flex;align-items:center;height:62px}
        .c1lanes .ln .lbl{width:${TX - 28 - 140 + 140 - 168}px;flex:none;font-size:17px}
        .c1lanes .trk{position:relative;flex:1;height:50px;border-left:2px solid var(--rule)}
        .c1lanes .blk{position:absolute;top:0;height:50px;margin-left:8px;display:flex;align-items:center;justify-content:center;border:2px solid var(--node);border-radius:8px;background:var(--bg);
          font:400 20px/1 var(--mono);color:var(--body);opacity:0;transform:translateX(-8px);transition:opacity .35s var(--ease),transform .35s var(--ease)}
        .c1lanes .lp.play .blk{opacity:1;transform:none;transition-delay:var(--d)}
        .c1lanes .blk.m{background:var(--accent-soft);border-color:var(--accent-b);color:var(--accent)}
        .c1lanes .blk.err{border-style:dashed;border-color:var(--bad);color:var(--bad)}
        .c1lanes .blk.h1{height:23px;font-size:16px}
        .c1lanes .blk.h2{top:27px;height:23px;font-size:16px}
      </style>
      <div class="kicker">Chapter 5</div><h2>Five model calls vs two</h2>
      <div class="panel lp" style="top:280px" data-on="1:play">
        <div class="lh"><b>Step 4 · our loop</b><span class="n">5 model calls</span></div>
        ${lane("model", blk(0, 1, "think", "m") + blk(2, 3, "think", "m") + blk(4, 5, "think", "m") + blk(6, 7, "think", "m") + blk(8, 9, "reply", "m"))}
        ${lane("network", blk(1, 2, "GET") + blk(3, 4, "522", "err") + blk(5, 6, "522", "err") + blk(7, 8, "GET"))}
      </div>
      <div class="panel lp" style="top:560px" data-on="2:play">
        <div class="lh"><b>Step 5 · code mode</b><span class="n">2 model calls</span></div>
        ${lane("model", blk(0, 1, "write", "m") + blk(2, 3, "reply", "m"))}
        ${lane("runtime", blk(1, 2, "run()"))}
        ${lane("network", blk(1, 2, "pikachu", "h1") + blk(1, 2, "charizard", "h2"))}
      </div>
      ${Deck.promptCorner(P4)}`,
  });

  Deck.checkpoint(5, "One program, a 30 s limit, two model calls.", [
    `Checkpoint, steps 4 and 5. Your own loop is a <code>while</code> over a union of actions. In code mode, the model writes one program that fans out, and only the result comes back. And a watchdog cancels anything that runs past 30 seconds. Guide: ${g("code-mode")}.`,
    "Up next, after this: we can't see what it did. Traces.",
  ]);
})();
