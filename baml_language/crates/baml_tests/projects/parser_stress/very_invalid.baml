// Invalid BAML
// Invariants:
//   - Doesn't crash the parser
//   - Doesn't break the StringTorture class above
function BodyTorture() -> int {
  own x = ¿;
  
  while \ {
      x += 1;
  }
}