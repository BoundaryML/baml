function nap() -> int {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(100n)) catch (e) { let e => 0 };
  1
}
function tree(depth: int) -> int {
  if (depth == 0) { return nap(); }
  let left = spawn { tree(depth - 1) };
  let right = spawn { tree(depth - 1) };
  (await left) + (await right) + 1
}
function main() -> int {
  tree(13)
}
