class Team {
  name: string
  tags: string[]
  parent: Team?
}

class Person {
  name: string
  age: int
  team: Team

  function my_team(self) -> Team {
    self.team
  }
}

class FreePlan {
  max_teams: int
}

class PaidPlan {
  seats: int
  coupon: string?
}

class Account {
  billing: FreePlan | PaidPlan
  items: (Team | Person | string)[]
}

class Registry {
  ordered: Team[]
  by_slug: map<string, Team?>
}

class Box<T> {
  value: T

  implements Container<T> {
    function get(self) -> T throws never {
      self.value
    }
  }
}

class Document {
  title: string
  payload: uint8array
}

class InvalidAge {
  provided: int
  min: int
}

class Progress {
  step: int
  label: string
}

class Counter {
  value: int
}

function rename_team(p: Person, new_name: string) -> Team {
  p.team.name = new_name;
  p.team
}

function make_registry() -> Registry {
  let core = Team { name: "Core", tags: ["bridge"], parent: null };
  Registry {
    ordered: [core],
    by_slug: { "core": core, "deprecated": null },
  }
}

function count_active(reg: Registry) -> int {
  let n = 0;
  for (let slug in reg.by_slug.keys()) {
    if (reg.by_slug[slug] != null) {
      n = n + 1;
    }
  }
  n
}

function make_cycle() -> Team {
  let a = Team { name: "A", tags: [], parent: null };
  let b = Team { name: "B", tags: [], parent: a };
  a.parent = b;
  a
}

function take_int_box(b: Box<int>) -> int {
  b.value
}

function make_str_box(s: string) -> Box<string> {
  Box { value: s }
}

function take_int_list(xs: int[]) -> int {
  xs.length()
}

function take_union_list(xs: (Team | Person)[]) -> int {
  xs.length()
}

function make_bytes_pair(b: uint8array) -> (uint8array, uint8array) {
  (b, b)
}

function bytes_first(b: uint8array) -> int {
  b[0]
}

function make_tuple(s: string, n: int) -> (string, int) {
  (s, n)
}

function echo_bigint(x: bigint) -> bigint {
  x
}

function echo_string(s: string) -> string {
  s
}

function set_adult_age(p: Person, age: int) -> null {
  if (age < 18) {
    throw InvalidAge { provided: age, min: 18 };
  }
  p.age = age;
  null
}

function run_pipeline(prog: Progress, on_step: (p: Progress) -> null throws never) -> string {
  prog.step = 1;
  prog.label = "fetch";
  on_step(prog);
  prog.step = 2;
  on_step(prog);
  prog.label
}

function make_incrementer(c: Counter) -> (int) -> int throws never {
  (delta: int) -> int {
    c.value = c.value + delta;
    c.value
  }
}

function spawn_team(name: string) -> baml.future.Future<Team, never> {
  spawn {
    Team { name: name, tags: ["async"], parent: null }
  }
}

function force_gc() -> null {
  baml.sys.collect_garbage();
  null
}

function make_int_box(n: int) -> Box<int> {
  Box { value: n }
}

function make_int_list() -> int[] {
  [1, 2, 3]
}

function make_str_list() -> string[] {
  ["a", "b"]
}

function make_cancel_token() -> baml.spawn.CancelToken {
  baml.spawn.CancelToken.new()
}

function make_unknown_closure(n: int) -> unknown {
  (x: int) -> int { x + n }
}

function echo_host_fn(f: (x: int) -> string throws never) -> (x: int) -> string throws never {
  f
}

function sleep_and_rename(p: Person, new_name: string) -> string {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(25));
  baml.sys.collect_garbage();
  p.team.name = new_name;
  p.team.name
}

class HostValuePair {
  hv: baml.host.Value
  n: int
}

function two_host_calls_with_team(f: (t: Team) -> int throws never) -> int {
  let t1 = Team { name: "One", tags: [], parent: null };
  let t2 = Team { name: "Two", tags: [], parent: null };
  let a = spawn { f(t1) };
  let b = spawn { f(t2) };
  (await a) + (await b)
}

function call_host_with_team_after_sleep(ms: int, f: (t: Team) -> int throws never) -> int {
  let t = Team { name: "Delayed", tags: [], parent: null };
  baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
  f(t)
}

function make_unencodable_list() -> unknown[] {
  [1, reflect.Type.of<baml.csv.ReaderOptions>()]
}

function make_unencodable_map() -> map<string, unknown> {
  { "keep": 42, "bad": reflect.Type.of<baml.csv.ReaderOptions>() }
}

interface Named {
  name: string

  function label(self) -> string throws never

  function greeting(self, prefix: string) -> string throws never {
    prefix + ":" + self.label()
  }
}

interface Container<T> {
  value: T

  function get(self) -> T throws never
}

interface Showable {
  function show(self) -> string throws never
}

implement Showable for int {
  function show(self) -> string throws never {
    "int:" + self.to_string()
  }
}

class NamedPerson {
  name: string
  age: int

  implements Named {
    function label(self) -> string throws never {
      "person:" + self.name
    }
  }
}

class NamedCompany {
  id: int
  name: string

  implements Named {
    function label(self) -> string throws never {
      "company:" + self.name
    }
  }
}

function as_named_person(p: NamedPerson) -> Named {
  p
}

function as_named_company(c: NamedCompany) -> Named {
  c
}

function read_named_label(n: Named) -> string {
  n.label()
}

function as_int_container(b: Box<int>) -> Container<int> {
  b
}

function read_int_container(c: Container<int>) -> int {
  c.get()
}

function show_it(s: Showable) -> string {
  s.show()
}

function identity<T>(x: T) -> T {
  x
}

interface Marker {}

class WithMarker {
  implements Marker {}
}

class NonMarker {}

class MarkedBox<T extends Marker> {
  name: string
  item: T

  implements Named {
    function label(self) -> string throws never {
      "marked:" + self.name
    }
  }
}
