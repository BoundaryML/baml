// Act 0, the cold open. No title slide: a cold open starts straight in.
(() => {
  const css = `
    <style>
      .cold .kicker{position:absolute;left:140px;top:96px}
      .cold .shot{left:140px;top:160px;width:1640px;height:800px}
      .cold .src{left:140px;top:978px}
      .stats{position:absolute;left:140px;right:140px;top:330px;display:grid;grid-template-columns:1fr 1fr;gap:28px}
      .stat{border:1.6px solid var(--rule);border-radius:20px;padding:44px 52px 48px;background:var(--bg)}
      .stat .k{font:500 24px/1 var(--sans);letter-spacing:.08em;text-transform:uppercase;color:var(--faint)}
      .stat .v{font:500 190px/1 var(--sans);color:var(--ink);margin-top:34px;font-variant-numeric:tabular-nums;letter-spacing:-.03em}
      .stat .d{font:400 30px/1.3 var(--sans);color:var(--muted);margin-top:22px}
      .stat.win{background:var(--lime);border-color:var(--lime-b)}
      .stat.win .v{color:var(--lime-t)}
      .stat.lose .v{color:var(--bad)}
      .cold h2.big{position:absolute;left:140px;top:150px;font-size:76px}
      .cold .stats.low{top:400px}
    </style>`;

  Deck.add({
    id: "arc3-launch",
    section: "talk",
    kind: "cold",
    notes: [
      "March 2026. The ARC Prize Foundation launches ARC-AGI-3: hundreds of little video games, no instructions, no rules, no stated goals. Over two million dollars in prizes.",
      "And this is the line everyone quoted.",
      "Humans: 100%. The best frontier AI: half a percent.",
    ],
    html: `${css}
      <div class="kicker">ARC Prize · 25 March 2026</div>
      <div class="shot" data-until="1" data-zoom='{"0":[0.2,0.12,0.6,0.4],"1":[0.25,0.8,0.5,0.2]}'>
        <div class="cv">
          <img src="screenshots/arc-agi-3-launch.webp" alt="Announcing ARC-AGI-3: Humans score 100%. Frontier AI scores 0.51%.">
          <div class="mark" data-at="1" style="left:25.7%;top:94.5%;width:21.8%;height:3.6%"></div>
        </div>
      </div>
      <a class="src" href="https://arcprize.org/blog/arc-agi-3-launch" target="_blank" data-until="1">arcprize.org/blog/arc-agi-3-launch</a>
      <h2 class="big" data-at="2">Humans: 100%. Frontier AI: 0.51%.</h2>
      <div class="stats low" data-at="2">
        <div class="stat"><div class="k">Humans</div><div class="v">100%</div></div>
        <div class="stat lose"><div class="k">Frontier AI</div><div class="v">0.51%</div></div>
      </div>`,
  });

  Deck.add({
    id: "prime-agent",
    section: "talk",
    kind: "cold",
    notes: [
      "Five months later, Prime Intellect publishes Prime Agent, a self-improving harness.",
      "95.5% on ARC-AGI-3 with Opus 5. The ARC-reported human expert baseline is 95.4%. Three runs: 95.0, 95.2, 95.5. Best of three: 99.97%, all 183 levels.",
      "So from half a percent to above the human expert baseline. (This is Prime Intellect's own number; check the ARC Prize leaderboard before the talk.)",
    ],
    html: `${css}
      <div class="kicker">Prime Intellect · 5 August 2026</div>
      <div class="shot" data-until="0" data-zoom='{"0":[0.25,0.16,0.5,0.5]}'>
        <img src="screenshots/prime-agent.webp" alt="Prime Agent: A self-improving RLM agent">
      </div>
      <div class="shot" data-at="1" data-anim="fade" data-until="1" data-zoom='{"0":[0.27,0.115,0.46,0.42]}'>
        <img src="screenshots/prime-agent-arc3-results.webp" alt="95.5% RHAE Best@1, which surpasses the ARC reported human expert baseline of 95.4%">
      </div>
      <a class="src" href="https://www.primeintellect.ai/blog/prime-agent" target="_blank" data-until="1">primeintellect.ai/blog/prime-agent</a>
      <h2 class="big" data-at="2">Five months later: 95.5%</h2>
      <div class="stats low" data-at="2">
        <div class="stat lose"><div class="k">Frontier AI · March</div><div class="v">0.51%</div></div>
        <div class="stat win"><div class="k">Prime Agent · August</div><div class="v">95.5%</div></div>
      </div>`,
  });

  Deck.add({
    id: "same-models",
    section: "talk",
    kind: "statement",
    notes: [
      "Prime Agent runs the same frontier models you can call today. In the same post they ran Opus 5 in Claude Code and GPT-5.6 in Codex, and got worse results than the official numbers. The difference is the harness: the program around the model. That's what this talk is about, and it's what we'll build today.",
    ],
    html: `<h2>Same models.<br><span data-at="1">Better harness.</span></h2>`,
  });
})();
