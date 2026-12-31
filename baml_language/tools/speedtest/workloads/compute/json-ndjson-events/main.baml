class Event {
  id: string
  session_id: string
  event_type: string
  role: string?
  content: string?
  tool_name: string?
  created_at: int
}

class Rng {
  seed: int
}

function draw(rng: Rng, n: int) -> int {
  rng.seed = rng.seed * 16807 % 2147483647;
  rng.seed % n
}

function setup() -> string[] {
  own rng = Rng { seed: 23 };
  own words = ["agent", "tool", "result", "latency", "token", "stream", "retry", "model", "prompt", "cache", "session", "vector"];
  own types = ["message", "tool_call", "tool_result", "status"];
  own roles = ["user", "assistant", "system"];
  own tools = ["search", "calculator", "browser", "shell"];
  own lines: string[] = [];
  for (own i = 0; i < 2000; i += 1) {
    own kind = draw(rng, 4);
    own parts: string[] = [];
    own length = 0;
    while (length < 290) {
      own word = words[draw(rng, 12)];
      parts.push(word);
      length += word.length() + 1;
    }
    own content = "\"" + parts.join(" ") + "\"";
    if (draw(rng, 3) == 0) { content = "\"" + parts.join(" ") + "\\n\\\"done\\\"\""; }
    if (kind == 3) { content = "null"; }
    own role = if (kind == 0) { "\"" + roles[draw(rng, 3)] + "\"" } else { "null" };
    own line = "{\"id\":\"evt_" + i.to_string() + "_" + draw(rng, 1000000).to_string() + "\"";
    line = line + ",\"session_id\":\"sess_" + draw(rng, 50).to_string() + "\"";
    line = line + ",\"event_type\":\"" + types[kind] + "\"";
    line = line + ",\"role\":" + role;
    line = line + ",\"content\":" + content;
    if (kind == 1 || kind == 2) { line = line + ",\"tool_name\":\"" + tools[draw(rng, 4)] + "\""; }
    line = line + ",\"extra\":{\"a\":[1,2,3],\"b\":\"z\"}";
    line = line + ",\"created_at\":" + (1700000000000 + i * 1000 + draw(rng, 1000)).to_string() + "}";
    lines.push(line);
  }
  lines
}

function run(lines: string[]) -> int {
  own check = 0;
  for (own line in lines) {
    own e = baml.json.decode<Event>(line);
    own h = e.created_at % 100000 + e.id.length() + e.session_id.length() + e.event_type.length();
    h += (e.role ?? "x").length() + (e.content ?? "nu").length() + (e.tool_name ?? "abc").length();
    check = (check + h) % 1000000007;
  }
  check
}

function main() -> int {
  run(setup())
}
