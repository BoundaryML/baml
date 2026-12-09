// Opening: title + sign-up QR, about me, the next 3 hours.
(() => {
  const qr = (size) => `<img src="assets/qr-cloud.svg" alt="QR code for cloud.boundaryml.com" style="width:${size}px;height:${size}px;display:block">`;

  Deck.add({
    id: "title",
    section: "talk",
    kind: "opening",
    notes: [
      "Leave this up while people sit down. Three things to get now, while the talk runs: BAML (<code>boundaryml.com/quickstart</code>), a Boundary Cloud account (scan the code: chapter 6 sends traces there, and sign-up is slow on conference Wi-Fi), and a model for the agent: a Claude Code subscription, or an Anthropic or OpenAI API key.",
    ],
    html: `
      <style>
        .opening .o-left{position:absolute;left:140px;top:0;bottom:0;width:980px;display:flex;flex-direction:column;justify-content:center}
        .opening h1{font-size:88px;line-height:1.05;letter-spacing:-.02em}
        .opening .o-logo{display:flex;align-items:center;gap:16px;margin-top:56px;font:500 26px/1 var(--sans);color:var(--muted)}
        .opening .o-logo img{width:40px;height:40px}
        .opening .o-need{margin-top:60px}
        .opening .o-need .kicker{margin-bottom:22px}
        .opening .o-need ol{margin:0;padding:0;list-style:none;display:flex;flex-direction:column;gap:20px}
        .opening .o-need li{display:flex;align-items:baseline;gap:20px;font:400 32px/1.3 var(--sans);color:var(--ink)}
        .opening .o-need .n{flex:none;width:44px;height:44px;border-radius:999px;display:grid;place-items:center;align-self:center;
          font:500 22px/1 var(--mono);color:var(--muted);background:var(--raised);border:1.6px solid var(--rule)}
        .opening .o-need small{display:block;margin-top:6px;font:400 26px/1.3 var(--mono);color:var(--muted)}
        .opening .o-deck{margin-top:52px;display:flex;align-items:baseline;gap:18px;font:400 26px/1 var(--sans);color:var(--muted)}
        .opening .o-deck a{font:500 32px/1.2 var(--mono);color:var(--ink);text-decoration:none}
        .opening .o-deck a:hover{color:var(--accent)}
        .opening .o-qr{position:absolute;right:140px;top:50%;transform:translateY(-50%);width:560px;padding:44px;text-align:center}
        .opening .o-qr .q{background:#fff;border-radius:16px;padding:34px;border:1.6px solid var(--rule)}
        .opening .o-qr .lbl{display:block;margin:34px 0 12px}
        .opening .o-qr .url{font:500 34px/1.2 var(--mono);color:var(--ink)}
      </style>
      <div class="o-left">
        <h1>BAML by example:<br>Self-improving agents</h1>
        <div class="o-logo"><img src="assets/baml-logomark-black.svg" alt="">Aaron Villalpando · Boundary</div>
        <div class="o-need">
          <div class="kicker">What you'll need</div>
          <ol>
            <li><span class="n">1</span><span>BAML<small>boundaryml.com/quickstart</small></span></li>
            <li><span class="n">2</span><span>A Boundary Cloud account<small>cloud.boundaryml.com</small></span></li>
            <li><span class="n">3</span><span>To run the agent: a Claude Code subscription, or an Anthropic or OpenAI API key</span></li>
          </ol>
        </div>
        <div class="o-deck">Slides <a href="https://boundaryml.com/aiesyd26/deck" target="_blank">boundaryml.com/aiesyd26/deck</a></div>
      </div>
      <div class="o-qr panel">
        <div class="q">${qr(410)}</div>
        <span class="lbl">Sign up now</span>
        <div class="url">cloud.boundaryml.com</div>
      </div>`,
  });

  Deck.add({
    id: "about",
    section: "talk",
    kind: "about",
    notes: [
      "I'm Aaron, one of the founders of Boundary. We make BAML, the programming language for agents. Before Boundary I worked at AWS and on Prime Video.",
      "(Optional: drop a photo at <code>public/aiesyd26/assets/aaron.jpg</code> and it shows on the left.)",
    ],
    steps: 1,
    html: `
      <style>
        .about{display:flex;align-items:center;gap:110px}
        .about .ph{width:420px;height:420px;border-radius:50%;flex:none;background:var(--panel);border:1.6px solid var(--rule);
          display:grid;place-items:center;font:500 120px/1 var(--serif);color:var(--faint);overflow:hidden}
        .about .ph img{width:100%;height:100%;object-fit:cover}
        .about h2{font-size:104px;line-height:1.05}
        .about .role{margin-top:34px;font:400 40px/1.4 var(--sans);color:var(--body)}
        .about .prev{margin-top:12px;font:400 40px/1.4 var(--sans);color:var(--muted)}
      </style>
      <div class="ph"><img src="assets/aaron.jpg" alt="" onerror="this.parentNode.remove()"></div>
      <div>
        <h2>Aaron Villalpando</h2>
        <div class="role">Co-founder, Boundary</div>
        <div class="prev">Previously AWS, Prime Video</div>
      </div>`,
  });

  Deck.add({
    id: "agenda",
    section: "talk",
    kind: "head agenda",
    notes: [
      "Here's the plan. Until 2:00, a talk: why you'd build a harness, workflows versus agents, and what stays strict. Then a short BAML primer and setup, and we start building. Then we keep building until 5:00 and finish the agent. Each step is a git tag, so if you fall behind, check out the next one.",
    ],
    html: `
      <style>
        .agenda .body{top:330px}
        .agenda .tl{margin-top:20px}
        .agenda .small-qr{position:absolute;right:0;bottom:0;display:flex;align-items:center;gap:18px;font:500 22px/1.2 var(--mono);color:var(--muted)}
      </style>
      <div class="kicker">Today</div>
      <h2>The plan for today</h2>
      <div class="body">
        ${Deck.timeline("", { big: true })}
        <div class="small-qr">${qr(120)}<span>cloud.boundaryml.com</span></div>
      </div>`,
  });
})();
