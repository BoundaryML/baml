function tree(depth: int) -> int {
  if (depth == 0) { return 1; }
  own left = spawn { tree(depth - 1) };
  own right = spawn { tree(depth - 1) };
  (await left) + (await right) + 1
}
function main() -> int {
  tree(13)
}
