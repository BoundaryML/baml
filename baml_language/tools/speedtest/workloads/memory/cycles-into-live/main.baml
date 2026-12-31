class Node {
  id: int
  value: int
  edges: Node[]
}

function setup() -> Node[] {
  own live: Node[] = [];
  own i = 0;
  while (i < 500000) {
    live.push(Node { id: i, value: (i * 7) % 1000, edges: [] });
    i += 1;
  }
  for (own node in live) { node.edges.push(live[(node.id + 1) % 500000]); }
  live
}

function run(live: Node[]) -> string {
  own n = live.length();
  own checksum = 0;
  for (own r = 0; r < 65536; r += 1) {
    own a = Node { id: r, value: r % 1000, edges: [] };
    own b = Node { id: r + 1, value: 0, edges: [a] };
    b.edges.push(live[(r * 7919) % n]);
    a.edges.push(b);
    own sum = 0;
    for (own edge in b.edges) { sum += edge.value; }
    checksum = (checksum * 31 + sum) % 1000000007;
  }
  n.to_string() + "," + checksum.to_string()
}

function main() -> string {
  run(setup())
}
