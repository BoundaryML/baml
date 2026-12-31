function nap() -> int {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(200n)) catch (e) { own e => 0 };
  1
}
function main() -> int {
  own a = spawn { nap() };
  own b = spawn { nap() };
  own c = spawn { nap() };
  (await a) + (await b) + (await c)
}
