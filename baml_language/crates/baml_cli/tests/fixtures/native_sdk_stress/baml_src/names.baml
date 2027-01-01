// Every keyword, builtin and prelude name of Python and TypeScript, and
// every helper and import alias the generated bodies use, that BAML
// accepts: as parameter names, as defaulted parameter names, and as
// field names. The SDKs must build and call these (a name that shadows
// something a generated body uses breaks it). Fields leave out names
// starting with `_` (a private field makes the class a handle) and
// `constructor` (breaks TypeScript classes on both back ends).

@baml.bridge.Export
class Fields {
  False: int
  None: int
  True: int
  and: int
  as: int
  assert: int
  async: int
  def: int
  del: int
  elif: int
  except: int
  finally: int
  from: int
  global: int
  import: int
  lambda: int
  nonlocal: int
  not: int
  or: int
  pass: int
  raise: int
  try: int
  with: int
  yield: int
  case: int
  type: int
  print: int
  len: int
  range: int
  object: int
  id: int
  input: int
  open: int
  super: int
  self: int?
  cls: int
  list: int
  dict: int
  str: int
  int: int
  float: int
  bool: int
  bytes: int
  set: int
  tuple: int
  frozenset: int
  iter: int
  next: int
  map: int
  filter: int
  zip: int
  sum: int
  min: int
  max: int
  abs: int
  any: int
  all: int
  repr: int
  hash: int
  isinstance: int
  issubclass: int
  getattr: int
  setattr: int
  hasattr: int
  callable: int
  vars: int
  dir: int
  format: int
  round: int
  sorted: int
  reversed: int
  enumerate: int
  exec: int
  eval: int
  compile: int
  globals: int
  locals: int
  property: int
  staticmethod: int
  classmethod: int
  Exception: int
  BaseException: int
  ValueError: int
  TypeError: int
  KeyError: int
  typing: int
  asyncio: int
  struct: int
  os: int
  sys: int
  json: int
  pydantic: int
  BaseModel: int
  Field: int
  Optional: int
  Union: int
  Any: int
  Literal: int
  annotations: int
  UNSET: int
  w: int
  b: int
  p: int
  v: int
  r: int
  e: int
  n: int
  q: int
  o: int
  x: int
  s: int
  i: int
  g: int
  k: int
  m: int
  t: int
  f: int
  c: int
  d: int
  u: int
  a0: int
  a1: int
  enc: int
  dec: int
  const: int
  debugger: int
  default: int
  delete: int
  do: int
  export: int
  extends: int?
  new: int
  null: int?
  switch: int
  this: int
  typeof: int
  var: int
  void: int
  static: int
  interface: int?
  package: int
  private: int
  protected: int
  public: int
  arguments: int
  undefined: int
  NaN: int
  Infinity: int
  Object: int
  Array: int
  String: int
  Number: int
  Boolean: int
  Symbol: int
  BigInt: int
  Map: int
  Set: int
  Promise: int
  Error: int
  JSON: int
  Math: int
  Date: int
  require: int
  module: int
  exports: int
  process: int
  Buffer: int
  globalThis: int
  prototype: int
  toString: int
  valueOf: int
  hasOwnProperty: int
  isPrototypeOf: int
  W: int
  Writer: int
  Reader: int
  OK: int
  writing: int
  own: int
  setKey: int
  objectOf: int
  plainObject: int
  hasKeys: int
  registry: int
  rt: int
  opts: int
  signal: int
  timeoutMs: int
  cancel: int
  trace: int
  then: int
}

@baml.bridge.Export
function names_params(False: int, None: int, True: int, and: int, as: int, assert: int, async: int, def: int, del: int, elif: int, except: int, finally: int, from: int, global: int, import: int, lambda: int, nonlocal: int, not: int, or: int, pass: int, raise: int, try: int, with: int, yield: int, case: int, type: int, _: int, print: int, len: int, range: int, object: int, id: int, input: int, open: int, super: int, cls: int, list: int, dict: int, str: int, int: int, float: int, bool: int, bytes: int, set: int, tuple: int, frozenset: int, iter: int, next: int, map: int, filter: int, zip: int, sum: int, min: int, max: int, abs: int, any: int, all: int, repr: int, hash: int, isinstance: int, issubclass: int, getattr: int, setattr: int, hasattr: int, callable: int, vars: int, dir: int, format: int, round: int, sorted: int, reversed: int, enumerate: int, exec: int, eval: int, compile: int, globals: int, locals: int, property: int, staticmethod: int, classmethod: int, Exception: int, BaseException: int, ValueError: int, TypeError: int, KeyError: int, typing: int, asyncio: int, struct: int, os: int, sys: int, json: int, pydantic: int, BaseModel: int, Field: int, Optional: int, Union: int, Any: int, Literal: int, annotations: int, _baml: int, _baml_c: int, _baml_rt: int, _baml_UNSET: int, _baml_extra: int, _c: int, _rt: int, _UNSET: int, _types: int, _rt_: int, UNSET: int, w: int, b: int, p: int, v: int, r: int, e: int, n: int, q: int, o: int, x: int, s: int, i: int, g: int, k: int, m: int, t: int, f: int, c: int, d: int, u: int, a0: int, a1: int, _OK: int, _new: int, _osa: int, enc: int, dec: int, const: int, debugger: int, default: int, delete: int, do: int, export: int, new: int, switch: int, this: int, typeof: int, var: int, void: int, static: int, package: int, private: int, protected: int, public: int, arguments: int, undefined: int, NaN: int, Infinity: int, Object: int, Array: int, String: int, Number: int, Boolean: int, Symbol: int, BigInt: int, Map: int, Set: int, Promise: int, Error: int, JSON: int, Math: int, Date: int, require: int, module: int, exports: int, process: int, Buffer: int, globalThis: int, constructor: int, prototype: int, __proto__: int, toString: int, valueOf: int, hasOwnProperty: int, isPrototypeOf: int, W: int, Writer: int, Reader: int, OK: int, writing: int, own: int, setKey: int, objectOf: int, plainObject: int, hasKeys: int, registry: int, rt: int, opts: int, signal: int, timeoutMs: int, cancel: int, trace: int, then: int) -> int {
  False + None + True + and + as + assert + async + def + del + elif + except + finally + from + global + import + lambda + nonlocal + not + or + pass + raise + try + with + yield + case + type + _ + print + len + range + object + id + input + open + super + cls + list + dict + str + int + float + bool + bytes + set + tuple + frozenset + iter + next + map + filter + zip + sum + min + max + abs + any + all + repr + hash + isinstance + issubclass + getattr + setattr + hasattr + callable + vars + dir + format + round + sorted + reversed + enumerate + exec + eval + compile + globals + locals + property + staticmethod + classmethod + Exception + BaseException + ValueError + TypeError + KeyError + typing + asyncio + struct + os + sys + json + pydantic + BaseModel + Field + Optional + Union + Any + Literal + annotations + _baml + _baml_c + _baml_rt + _baml_UNSET + _baml_extra + _c + _rt + _UNSET + _types + _rt_ + UNSET + w + b + p + v + r + e + n + q + o + x + s + i + g + k + m + t + f + c + d + u + a0 + a1 + _OK + _new + _osa + enc + dec + const + debugger + default + delete + do + export + new + switch + this + typeof + var + void + static + package + private + protected + public + arguments + undefined + NaN + Infinity + Object + Array + String + Number + Boolean + Symbol + BigInt + Map + Set + Promise + Error + JSON + Math + Date + require + module + exports + process + Buffer + globalThis + constructor + prototype + __proto__ + toString + valueOf + hasOwnProperty + isPrototypeOf + W + Writer + Reader + OK + writing + own + setKey + objectOf + plainObject + hasKeys + registry + rt + opts + signal + timeoutMs + cancel + trace + then
}

@baml.bridge.Export
function names_defaults(first: int, False: int = 1, None: int = 1, True: int = 1, and: int = 1, as: int = 1, assert: int = 1, async: int = 1, def: int = 1, del: int = 1, elif: int = 1, except: int = 1, finally: int = 1, from: int = 1, global: int = 1, import: int = 1, lambda: int = 1, nonlocal: int = 1, not: int = 1, or: int = 1, pass: int = 1, raise: int = 1, try: int = 1, with: int = 1, yield: int = 1, case: int = 1, type: int = 1, _: int = 1, print: int = 1, len: int = 1, range: int = 1, object: int = 1, id: int = 1, input: int = 1, open: int = 1, super: int = 1, cls: int = 1, list: int = 1, dict: int = 1, str: int = 1, int: int = 1, float: int = 1, bool: int = 1, bytes: int = 1, set: int = 1, tuple: int = 1, frozenset: int = 1, iter: int = 1, next: int = 1, map: int = 1, filter: int = 1, zip: int = 1, sum: int = 1, min: int = 1, max: int = 1, abs: int = 1, any: int = 1, all: int = 1, repr: int = 1, hash: int = 1, isinstance: int = 1, issubclass: int = 1, getattr: int = 1, setattr: int = 1, hasattr: int = 1, callable: int = 1, vars: int = 1, dir: int = 1, format: int = 1, round: int = 1, sorted: int = 1, reversed: int = 1, enumerate: int = 1, exec: int = 1, eval: int = 1, compile: int = 1, globals: int = 1, locals: int = 1, property: int = 1, staticmethod: int = 1, classmethod: int = 1, Exception: int = 1, BaseException: int = 1, ValueError: int = 1, TypeError: int = 1, KeyError: int = 1, typing: int = 1, asyncio: int = 1, struct: int = 1, os: int = 1, sys: int = 1, json: int = 1, pydantic: int = 1, BaseModel: int = 1, Field: int = 1, Optional: int = 1, Union: int = 1, Any: int = 1, Literal: int = 1, annotations: int = 1, _baml: int = 1, _baml_c: int = 1, _baml_rt: int = 1, _baml_UNSET: int = 1, _baml_extra: int = 1, _c: int = 1, _rt: int = 1, _UNSET: int = 1, _types: int = 1, _rt_: int = 1, UNSET: int = 1, w: int = 1, b: int = 1, p: int = 1, v: int = 1, r: int = 1, e: int = 1, n: int = 1, q: int = 1, o: int = 1, x: int = 1, s: int = 1, i: int = 1, g: int = 1, k: int = 1, m: int = 1, t: int = 1, f: int = 1, c: int = 1, d: int = 1, u: int = 1, a0: int = 1, a1: int = 1, _OK: int = 1, _new: int = 1, _osa: int = 1, enc: int = 1, dec: int = 1, const: int = 1, debugger: int = 1, default: int = 1, delete: int = 1, do: int = 1, export: int = 1, new: int = 1, switch: int = 1, this: int = 1, typeof: int = 1, var: int = 1, void: int = 1, static: int = 1, package: int = 1, private: int = 1, protected: int = 1, public: int = 1, arguments: int = 1, undefined: int = 1, NaN: int = 1, Infinity: int = 1, Object: int = 1, Array: int = 1, String: int = 1, Number: int = 1, Boolean: int = 1, Symbol: int = 1, BigInt: int = 1, Map: int = 1, Set: int = 1, Promise: int = 1, Error: int = 1, JSON: int = 1, Math: int = 1, Date: int = 1, require: int = 1, module: int = 1, exports: int = 1, process: int = 1, Buffer: int = 1, globalThis: int = 1, constructor: int = 1, prototype: int = 1, __proto__: int = 1, toString: int = 1, valueOf: int = 1, hasOwnProperty: int = 1, isPrototypeOf: int = 1, W: int = 1, Writer: int = 1, Reader: int = 1, OK: int = 1, writing: int = 1, own: int = 1, setKey: int = 1, objectOf: int = 1, plainObject: int = 1, hasKeys: int = 1, registry: int = 1, rt: int = 1, opts: int = 1, signal: int = 1, timeoutMs: int = 1, cancel: int = 1, trace: int = 1, then: int = 1) -> int {
  first + False + None + True + and + as + assert + async + def + del + elif + except + finally + from + global + import + lambda + nonlocal + not + or + pass + raise + try + with + yield + case + type + _ + print + len + range + object + id + input + open + super + cls + list + dict + str + int + float + bool + bytes + set + tuple + frozenset + iter + next + map + filter + zip + sum + min + max + abs + any + all + repr + hash + isinstance + issubclass + getattr + setattr + hasattr + callable + vars + dir + format + round + sorted + reversed + enumerate + exec + eval + compile + globals + locals + property + staticmethod + classmethod + Exception + BaseException + ValueError + TypeError + KeyError + typing + asyncio + struct + os + sys + json + pydantic + BaseModel + Field + Optional + Union + Any + Literal + annotations + _baml + _baml_c + _baml_rt + _baml_UNSET + _baml_extra + _c + _rt + _UNSET + _types + _rt_ + UNSET + w + b + p + v + r + e + n + q + o + x + s + i + g + k + m + t + f + c + d + u + a0 + a1 + _OK + _new + _osa + enc + dec + const + debugger + default + delete + do + export + new + switch + this + typeof + var + void + static + package + private + protected + public + arguments + undefined + NaN + Infinity + Object + Array + String + Number + Boolean + Symbol + BigInt + Map + Set + Promise + Error + JSON + Math + Date + require + module + exports + process + Buffer + globalThis + constructor + prototype + __proto__ + toString + valueOf + hasOwnProperty + isPrototypeOf + W + Writer + Reader + OK + writing + own + setKey + objectOf + plainObject + hasKeys + registry + rt + opts + signal + timeoutMs + cancel + trace + then
}

@baml.bridge.Export
function names_make_fields() -> Fields {
  Fields { False: 0, None: 1, True: 2, and: 3, as: 4, assert: 5, async: 6, def: 7, del: 8, elif: 9, except: 10, finally: 11, from: 12, global: 13, import: 14, lambda: 15, nonlocal: 16, not: 17, or: 18, pass: 19, raise: 20, try: 21, with: 22, yield: 23, case: 24, type: 25, print: 26, len: 27, range: 28, object: 29, id: 30, input: 31, open: 32, super: 33, cls: 35, list: 36, dict: 37, str: 38, int: 39, float: 40, bool: 41, bytes: 42, set: 43, tuple: 44, frozenset: 45, iter: 46, next: 47, map: 48, filter: 49, zip: 50, sum: 51, min: 52, max: 53, abs: 54, any: 55, all: 56, repr: 57, hash: 58, isinstance: 59, issubclass: 60, getattr: 61, setattr: 62, hasattr: 63, callable: 64, vars: 65, dir: 66, format: 67, round: 68, sorted: 69, reversed: 70, enumerate: 71, exec: 72, eval: 73, compile: 74, globals: 75, locals: 76, property: 77, staticmethod: 78, classmethod: 79, Exception: 80, BaseException: 81, ValueError: 82, TypeError: 83, KeyError: 84, typing: 85, asyncio: 86, struct: 87, os: 88, sys: 89, json: 90, pydantic: 91, BaseModel: 92, Field: 93, Optional: 94, Union: 95, Any: 96, Literal: 97, annotations: 98, UNSET: 99, w: 100, b: 101, p: 102, v: 103, r: 104, e: 105, n: 106, q: 107, o: 108, x: 109, s: 110, i: 111, g: 112, k: 113, m: 114, t: 115, f: 116, c: 117, d: 118, u: 119, a0: 120, a1: 121, enc: 122, dec: 123, const: 124, debugger: 125, default: 126, delete: 127, do: 128, export: 129, new: 131, switch: 133, this: 134, typeof: 135, var: 136, void: 137, static: 138, package: 140, private: 141, protected: 142, public: 143, arguments: 144, undefined: 145, NaN: 146, Infinity: 147, Object: 148, Array: 149, String: 150, Number: 151, Boolean: 152, Symbol: 153, BigInt: 154, Map: 155, Set: 156, Promise: 157, Error: 158, JSON: 159, Math: 160, Date: 161, require: 162, module: 163, exports: 164, process: 165, Buffer: 166, globalThis: 167, prototype: 168, toString: 169, valueOf: 170, hasOwnProperty: 171, isPrototypeOf: 172, W: 173, Writer: 174, Reader: 175, OK: 176, writing: 177, own: 178, setKey: 179, objectOf: 180, plainObject: 181, hasKeys: 182, registry: 183, rt: 184, opts: 185, signal: 186, timeoutMs: 187, cancel: 188, trace: 189, then: 190 }
}

@baml.bridge.Export
function names_echo_fields(f: Fields) -> Fields { f }
