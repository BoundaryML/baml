class Node {
  id: int
  value: int
  edges: Node[]
  parent: Node | null
}

function request(r: int, n: int) -> int {
  own nodes: Node[] = [];
  own i = 0;
  while (i < n) {
    nodes.push(Node { id: i, value: (r * 31 + i * 17) % 1000, edges: [], parent: null });
    i += 1;
  }
  for (own node in nodes) {
    node.edges.push(nodes[(node.id + 1) % n]);
    node.edges.push(nodes[(node.id * 7 + r) % n]);
    node.parent = nodes[node.id / 2];
  }
  own sum = 0;
  for (own node in nodes) {
    for (own edge in node.edges) { sum += edge.value; }
    own parent = node.parent;
    if (parent != null) {
      own p: Node = parent;
      sum += p.id;
    }
  }
  sum
}

function main() -> string {
  own requests = 64;
  own nodes = 256;
  own checksum = 0;
  for (own r = 0; r < requests; r += 1) {
    checksum = (checksum * 31 + request(r, nodes)) % 1000000007;
  }
  (requests * nodes).to_string() + "," + checksum.to_string()
}
