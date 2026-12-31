function nap() -> int {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(100n)) catch (e) { own e => 0 };
  1
}
function tree(depth: int) -> int {
  if (depth == 0) { return nap(); }
  own left = spawn { tree(depth - 1) };
  own right = spawn { tree(depth - 1) };
  (await left) + (await right) + 1
}
function main() -> int {
  tree(13)
}
