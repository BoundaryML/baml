// Concurrent streams beside a large live heap: 16 spawned tasks each build and
// keep a document of 8,000 records (strings, arrays and parent pointers), then
// make 40,000 short-lived summaries that point into it. The old generation is
// large and shared by many tasks, so a full collection has a lot to trace
// while every task waits.
class Doc {
  id: int
  title: string
  words: string[]
  parent: Doc | null
}

function build(seed: int, n: int) -> Doc[] {
  let docs: Doc[] = [];
  let i = 0;
  while (i < n) {
    let parent: Doc | null = null;
    if (i > 0) { parent = docs[(i - 1) / 2]; }
    let title = "doc-" + seed.to_string() + "-" + i.to_string();
    docs.push(Doc { id: i, title: title, words: [title, "w" + (i % 97).to_string(), "x"], parent: parent });
    i += 1;
  }
  docs
}

function stream(seed: int) -> int {
  let docs = build(seed, 8000);
  let n = docs.length();
  let checksum = 0;
  let state = seed + 1;
  let k = 0;
  while (k < 40000) {
    state = state * 48271 % 2147483647;
    let d = docs[state % n];
    let summary = Doc { id: k, title: d.title + "!", words: [d.title, d.words[1]], parent: d };
    let up: Doc | null = summary.parent;
    let depth = 0;
    while (up != null && depth < 3) {
      let doc: Doc = up;
      checksum = (checksum + doc.id + summary.title.length()) % 1000000007;
      up = doc.parent;
      depth += 1;
    }
    k += 1;
  }
  checksum
}

function main() -> int {
  let f0 = spawn { stream(0) };
  let f1 = spawn { stream(1) };
  let f2 = spawn { stream(2) };
  let f3 = spawn { stream(3) };
  let f4 = spawn { stream(4) };
  let f5 = spawn { stream(5) };
  let f6 = spawn { stream(6) };
  let f7 = spawn { stream(7) };
  let f8 = spawn { stream(8) };
  let f9 = spawn { stream(9) };
  let f10 = spawn { stream(10) };
  let f11 = spawn { stream(11) };
  let f12 = spawn { stream(12) };
  let f13 = spawn { stream(13) };
  let f14 = spawn { stream(14) };
  let f15 = spawn { stream(15) };
  ((await f0) + (await f1) + (await f2) + (await f3) + (await f4) + (await f5) + (await f6) + (await f7)
    + (await f8) + (await f9) + (await f10) + (await f11) + (await f12) + (await f13) + (await f14)
    + (await f15)) % 1000000007
}
