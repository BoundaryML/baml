class Search { tool: "search", query: string, limit: int? }
class Calc { tool: "calc", op: "add" | "sub" | "mul", a: int, b: int }
class Finish { tool: "finish", answer: string, confidence: "low" | "medium" | "high" }
type Action = Search | Calc | Finish
class AgentState {
  scratch: map<string, int>
  history: string[]
  steps: int
  retries: int
  answer: string?
}
class AgentFailed { retries: int }
function fake_search(query: string, limit: int) -> int {
  own h = 0;
  for (own c in query.to_code_points()) { h = (h * 31 + c) % 1000003; }
  h % (limit * 100)
}
function step(state: AgentState, action: Action) -> bool {
  state.steps += 1;
  match (action) {
    Search => {
      own value = fake_search(action.query, action.limit ?? 10);
      state.scratch[action.query] = value;
      state.history.push("search:" + action.query + "=" + value.to_string());
      false
    },
    Calc => {
      own value = match (action.op) {
        "add" => action.a + action.b,
        "sub" => action.a - action.b,
        "mul" => action.a * action.b,
      };
      state.scratch["calc" + state.steps.to_string()] = value;
      state.history.push("calc:" + action.op + "=" + value.to_string());
      false
    },
    Finish => {
      state.answer = action.answer + "/" + action.confidence;
      state.history.push("finish");
      true
    },
  }
}
function run_conversation(turns: string[]) -> AgentState {
  own state = AgentState { scratch: {}, history: [], steps: 0, retries: 0, answer: null };
  for (own raw in turns) {
    own action: Action? = baml.json.decode<Action>(raw) catch (_) { own _ => null };
    if (action == null) {
      state.retries += 1;
      state.history.push("retry");
      if (state.retries > 2) { throw AgentFailed { retries: state.retries }; }
    } else {
      if (step(state, action)) { break; }
    }
  }
  state
}
class Rng {
  seed: int
}

function draw(rng: Rng, n: int) -> int {
  rng.seed = rng.seed * 16807 % 2147483647;
  rng.seed % n
}

function conversations(count: int) -> string[][] {
  own rng = Rng { seed: 17 };
  own words = ["weather", "paris", "capital", "population", "rust", "python", "llm", "agent", "tokens", "latency"];
  own ops = ["add", "sub", "mul"];
  own levels = ["low", "medium", "high"];
  own convs: string[][] = [];
  for (own c = 0; c < count; c += 1) {
    own turns: string[] = [];
    own n = 2 + draw(rng, 6);
    for (own t = 0; t < n; t += 1) {
      own kind = draw(rng, 10);
      if (kind < 4) {
        own q: string[] = [];
        own m = 1 + draw(rng, 3);
        for (own k = 0; k < m; k += 1) { q.push(words[draw(rng, 10)]); }
        own r = "{\"tool\": \"search\", \"query\": \"" + q.join(" ") + "\"";
        if (draw(rng, 2) == 1) { r = r + ", \"limit\": " + (1 + draw(rng, 9)).to_string(); }
        turns.push(r + "}");
      } else if (kind < 7) {
        own op = ops[draw(rng, 3)];
        own a = draw(rng, 1000);
        own b = draw(rng, 1000);
        turns.push("{\"tool\": \"calc\", \"op\": \"" + op + "\", \"a\": " + a.to_string() + ", \"b\": " + b.to_string() + "}");
      } else if (kind == 7) {
        turns.push("{\"tool\": \"search\", \"query\": \"broken\"}".slice(0, 5 + draw(rng, 10)));
      } else if (kind == 8) {
        turns.push("{\"tool\": \"browse\", \"url\": \"http://x\"}");
      } else {
        turns.push("{\"tool\": \"calc\", \"op\": \"add\", \"a\": " + draw(rng, 10).to_string() + "}");
      }
    }
    own answer = draw(rng, 100000);
    turns.push("{\"tool\": \"finish\", \"answer\": \"answer " + answer.to_string() + "\", \"confidence\": \"" + levels[draw(rng, 3)] + "\"}");
    convs.push(turns);
  }
  convs
}

function main() -> int {
  own convs = conversations(300);
  own check = 0;
  for (own pass = 0; pass < 3; pass += 1) {
    for (own turns in convs) {
      own score = 0;
      own state = run_conversation(turns) catch (e) {
        AgentFailed => { score = 7 + e.retries; null }
      };
      if (state != null) {
        own total = 0;
        for (own v in state.scratch.values()) { total += v; }
        own answer = state.answer ?? "";
        score = state.steps * 1000 + state.retries * 100 + answer.length() + state.history.length() * 3 + (total % 9973 + 9973) % 9973;
      }
      check = (check * 31 + score) % 1000000007;
    }
  }
  check
}
