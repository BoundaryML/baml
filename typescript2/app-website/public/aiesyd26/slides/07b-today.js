// Slide 77: what we build today. The ladder with rungs 1 to 3, then the workshop architecture,
// all lit, the strict parts marked, then back to step 1.
(() => {
  // the boxes we keep strict: the model never changes them
  const strict = { approvals: "wait", secrets: "wait", cloud: "wait", users: "wait" };

  Deck.add({
    id: "today-ladder",
    section: "talk",
    kind: "head today-l",
    notes: [
      "This afternoon we build an agent. On the ladder, that's rungs 1 to 3: first it picks one tool per turn, then it writes whole programs, then it keeps and edits its own code. We don't go to rung 4.",
    ],
    html: `
      <style>.today-l .ladder{position:absolute}</style>
      <div class="kicker">&nbsp;</div>
      <h2>What we'll build: rungs 1 to 3</h2>
      ${Deck.ladder({ done: [1, 2, 3], style: "left:140px;top:300px;width:1100px",
        attrs: { 0: 'data-on="0:dim"', 4: 'data-on="0:dim"' } })}`,
  });

  Deck.add({
    id: "today",
    section: "talk",
    kind: "head today",
    notes: [
      "And this is the program. One BAML program: a chat UI, an agent loop, a sandbox that compiles the model's code, a toolbox it saves tools into, and so on.",
      "While the model gets more freedom, these parts stay strict. Approvals, secrets, traces and user tags are ours. The model can't edit them, and they don't depend on it behaving. That's the \"what\" from the last act.",
      "But we start here: a browser and a server that echoes. Fifteen git tags from here to the whole thing. If you fall behind, check out the next tag. Next, a short BAML primer, then we set up.",
    ],
    html: `
      <div class="kicker">&nbsp;</div>
      <h2>The guardrails stay strict</h2>
      ${Deck.arch({ upto: 15, states: { 1: { mark: strict }, 2: { upto: 1, mark: {} } } })}`,
  });
})();
