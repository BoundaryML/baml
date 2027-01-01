// A callback lets through an error a nested call threw under a throws union.
// The nested function and the callback declare the same members in another
// order (or another union): the value the callback forwards must name the
// member at the callback's site, not the nested function's.
@baml.bridge.Export
class OrdA {
  a: string
}

@baml.bridge.Export
class OrdB {
  b: int
}

@baml.bridge.Export
function ord_inner(k: int) -> int throws OrdB | OrdA {
  if (k == 0) { throw OrdA { a: "x" } }
  throw OrdB { b: 7 }
}

@baml.bridge.Export
function ord_outer(f: (int) -> int throws OrdA | OrdB, k: int) -> string {
  let r = {
    let v = f(k);
    `ok ${v}`
  } catch (e) {
    OrdA => `OrdA ${e.a}`,
    OrdB => `OrdB ${e.b}`,
  };
  r
}

@baml.bridge.Export
function ord_num_inner(k: int) -> int throws int | float {
  if (k == 0) { throw 3 }
  if (k == 1) { throw 2.5 }
  throw 2.0
}

@baml.bridge.Export
function ord_num_outer(f: (int) -> int throws float | int, k: int) -> string {
  let r = {
    let v = f(k);
    `ok ${v}`
  } catch (e) {
    let x: float => `float ${x}`,
    let n: int => `int ${n}`,
  };
  r
}

// The callback's throws union lacks OrdB.
@baml.bridge.Export
function ord_lacks_outer(f: (int) -> int throws OrdA | MyError, k: int) -> string {
  let r = {
    let v = f(k);
    `ok ${v}`
  } catch (e) {
    OrdA => `OrdA ${e.a}`,
    MyError => `MyError ${e.code}`,
  };
  r
}
