// Young objects stored into old ones: setup() builds 200,000 long-lived nodes
// once, untimed. Each job takes 200,000 steps that hang a fresh leaf off a
// pseudo-random old node (a field store, so the write barrier marks a card)
// and read back an older leaf. Minor collections must scan the dirty cards.
class Leaf {
  v: int
}

class Node {
  id: int
  child: Leaf | null
}

function setup() -> Node[] {
  let nodes: Node[] = [];
  let i = 0;
  while (i < 200000) {
    nodes.push(Node { id: i, child: null });
    i += 1;
  }
  nodes
}

function run(nodes: Node[]) -> int {
  let n = nodes.length();
  let checksum = 0;
  let state = 777;
  let k = 0;
  while (k < 200000) {
    state = state * 48271 % 2147483647;
    let node = nodes[state % n];
    let prev = node.child;
    if (prev != null) {
      let leaf: Leaf = prev;
      checksum = (checksum + leaf.v) % 1000000007;
    }
    node.child = Leaf { v: k + node.id };
    k += 1;
  }
  checksum
}

function main() -> int {
  run(setup())
}
