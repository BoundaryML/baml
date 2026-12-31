class TNode {
  value: int
  parent: TNode | null
  children: TNode[]
}

function setup() -> TNode {
  own nodes: TNode[] = [];
  own i = 0;
  while (i < 262144) {
    own parent: TNode | null = null;
    if (i > 0) { parent = nodes[(i - 1) / 2]; }
    own node = TNode { value: (i * 13) % 1000, parent: parent, children: [] };
    if (parent != null) {
      own p: TNode = parent;
      p.children.push(node);
    }
    nodes.push(node);
    i += 1;
  }
  nodes[0]
}

function sum(node: TNode) -> int {
  own total = node.value;
  for (own child in node.children) { total += sum(child); }
  total
}

function run(tree: TNode) -> int {
  sum(tree)
}

function main() -> int {
  run(setup())
}
