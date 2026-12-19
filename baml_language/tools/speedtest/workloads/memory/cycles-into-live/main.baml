class Node {
  id: int
  value: int
  edges: Node[]
}

function setup() -> Node[] {
  let live: Node[] = [];
  let i = 0;
  while (i < 500000) {
    live.push(Node { id: i, value: (i * 7) % 1000, edges: [] });
    i += 1;
  }
  for (let node in live) { node.edges.push(live[(node.id + 1) % 500000]); }
  live
}

function run(live: Node[]) -> string {
  let n = live.length();
  let checksum = 0;
  for (let r = 0; r < 65536; r += 1) {
    let a = Node { id: r, value: r % 1000, edges: [] };
    let b = Node { id: r + 1, value: 0, edges: [a] };
    b.edges.push(live[(r * 7919) % n]);
    a.edges.push(b);
    let sum = 0;
    for (let edge in b.edges) { sum += edge.value; }
    checksum = (checksum * 31 + sum) % 1000000007;
  }
  n.to_string() + "," + checksum.to_string()
}

function main() -> string {
  run(setup())
}
