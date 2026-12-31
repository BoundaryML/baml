class Payload { left: Payload?, right: Payload?, array: int[], text: string }
class SplayNode { key: int, value: Payload, left: SplayNode?, right: SplayNode? }
class SplayTree { top: SplayNode?, seed: int }
function payload(depth: int, tag: int) -> Payload {
  if (depth == 0) {
    return Payload { left: null, right: null, array: [0, 1, 2, 3, 4, 5, 6, 7, 8, 9], text: "String for key " + tag.to_string() + " in leaf node" };
  }
  Payload { left: payload(depth - 1, tag), right: payload(depth - 1, tag), array: [], text: "" }
}
function splay(tree: SplayTree, key: int) -> int {
  own start = tree.top;
  if (start == null) { return 0; }
  own dummy = SplayNode { key: 0, value: Payload { left: null, right: null, array: [], text: "" }, left: null, right: null };
  own left = dummy;
  own right = dummy;
  own current = start;
  while (true) {
    if (key < current.key) {
      own cl = current.left;
      if (cl == null) { break; }
      if (key < cl.key) {
        current.left = cl.right;
        cl.right = current;
        current = cl;
        own next = current.left;
        if (next == null) { break; }
      }
      right.left = current;
      right = current;
      own next = current.left;
      if (next == null) { break; }
      current = next;
    } else if (key > current.key) {
      own cr = current.right;
      if (cr == null) { break; }
      if (key > cr.key) {
        current.right = cr.left;
        cr.left = current;
        current = cr;
        own next = current.right;
        if (next == null) { break; }
      }
      left.right = current;
      left = current;
      own next = current.right;
      if (next == null) { break; }
      current = next;
    } else {
      break;
    }
  }
  left.right = current.left;
  right.left = current.right;
  current.left = dummy.right;
  current.right = dummy.left;
  tree.top = current;
  0
}
function insert(tree: SplayTree, key: int, value: Payload) -> bool {
  own t = tree.top;
  if (t == null) {
    tree.top = SplayNode { key: key, value: value, left: null, right: null };
    return true;
  }
  splay(tree, key);
  own r = tree.top;
  if (r == null || r.key == key) { return false; }
  own node = SplayNode { key: key, value: value, left: null, right: null };
  if (key > r.key) {
    node.left = r;
    node.right = r.right;
    r.right = null;
  } else {
    node.right = r;
    node.left = r.left;
    r.left = null;
  }
  tree.top = node;
  true
}
function remove(tree: SplayTree, key: int) -> int {
  splay(tree, key);
  own r = tree.top;
  if (r == null || r.key != key) { return 0; }
  own l = r.left;
  if (l == null) {
    tree.top = r.right;
  } else {
    own rest = r.right;
    tree.top = l;
    splay(tree, key);
    own nr = tree.top;
    if (nr != null) { nr.right = rest; }
  }
  1
}
function greatest_less_than(tree: SplayTree, key: int) -> int {
  splay(tree, key);
  own r = tree.top;
  if (r == null) { return -1; }
  if (r.key < key) { return r.key; }
  own l = r.left;
  if (l == null) { return -1; }
  own cur: SplayNode = l;
  while (true) {
    own next = cur.right;
    if (next == null) { break; }
    cur = next;
  }
  cur.key
}
function next_key(tree: SplayTree) -> int {
  tree.seed = tree.seed * 16807 % 2147483647;
  tree.seed % 1000000
}
function insert_new(tree: SplayTree) -> int {
  while (true) {
    own key = next_key(tree);
    if (insert(tree, key, payload(4, key))) { return key; }
  }
  0
}
function main() -> int {
  own tree = SplayTree { top: null, seed: 49734321 };
  for (own i = 0; i < 2000; i += 1) { insert_new(tree); }
  for (own i = 0; i < 4000; i += 1) {
    own key = insert_new(tree);
    own g = greatest_less_than(tree, key);
    if (g < 0) { remove(tree, key); } else { remove(tree, g); }
  }
  own sum = 0;
  own count = 0;
  own stack: SplayNode[] = [];
  own t = tree.top;
  if (t != null) { stack.push(t); }
  while (stack.length() > 0) {
    own n = stack.pop();
    if (n == null) { break; }
    count += 1;
    sum = (sum + n.key * 7 + n.value.text.length()) % 1000000007;
    own l = n.left;
    if (l != null) { stack.push(l); }
    own r = n.right;
    if (r != null) { stack.push(r); }
  }
  sum * 10000 + count
}
