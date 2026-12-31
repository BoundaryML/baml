function tree(depth: int) -> int {
  if (depth == 0) { return 1; }
  let left = spawn { tree(depth - 1) };
  let right = spawn { tree(depth - 1) };
  (await left) + (await right) + 1
}
function main() -> int {
  tree(13)
}
