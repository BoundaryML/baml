class Box<T> { v: T, }

function optional<T>() -> reflect.Type { reflect.Type.of<T | null>() }
function wrap<T>(x: T) -> Box<T | null> { Box<T | null>{ v: x } }
function make<T>(x: T) -> Box<T> { Box<T>{ v: x } }

function type_equality() -> string {
  let m: map<reflect.Type, string> = {};
  m[reflect.Type.of<int | null>()] = "found";
  let a: unknown = wrap<int | null>(1);
  let b: unknown = make<int | null>(1);
  let c: unknown = make<int | string>(1);
  let d: unknown = make<string | int>(1);
  `literal=${reflect.Type.of<1 | int>() == reflect.Type.of<int>()} different=${reflect.Type.of<int>() == reflect.Type.of<string>()} nested=${optional<int | null>() == reflect.Type.of<int | null>()} map=${m.get(optional<int | null>()) ?? "MISS"} box_null=${a == b} box_order=${c == d}`
}
