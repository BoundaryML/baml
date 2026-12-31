// Which function fits which: a function fits when it asks for no more, and
// promises no less, than the type says.

class Item {
    mut name: string,
    tags: string[],
}

// ─── Who may call it ─────────────────────────────────────────────────────────

function kinds(
    own looks: () -> int throws never,
    own changes: mut () -> int throws never,
    own ends: once () -> int throws never,
) -> void {
    own a: mut () -> int throws never = looks;
    own b: once () -> int throws never = looks;
    own c: once () -> int throws never = changes;
    own d: () -> int throws never = changes; // error
    own e: () -> int throws never = ends; // error
    own f: mut () -> int throws never = ends; // error
}

// ─── What a parameter holds ──────────────────────────────────────────────────

function holds(
    own looks: (Item) -> void throws never,
    own changes: (mut Item) -> void throws never,
    own takes: (own Item) -> void throws never,
) -> void {
    own a: (Item) -> void throws never = looks;
    own b: (mut Item) -> void throws never = looks; // error
    own c: (own Item) -> void throws never = looks; // error
    own d: (Item) -> void throws never = changes; // error
    own e: (own Item) -> void throws never = changes; // error
    own f: (Item) -> void throws never = takes; // error
}

// ─── Types ───────────────────────────────────────────────────────────────────

function types(
    own wide: (int | string) -> int throws never,
    own wide_mut: (mut (int | string)) -> int throws never,
    own wide_own: (own int | string) -> int throws never,
) -> void {
    own a: (int) -> int | null throws never = wide;
    own b: (own int) -> int throws never = wide_own;
    own c: (mut int) -> int throws never = wide_mut; // error
    own d: (mut int | string) -> int | null throws never = wide_mut;
}

// ─── What it lends ───────────────────────────────────────────────────────────

function lending(
    own none: (item: Item) -> string throws never,
    own name: (item: Item) -> string lends { item.name } throws never,
    own whole: (item: Item) -> string lends { item } throws never,
    own changed: (mut item: Item) -> string lends mut { mut item.name } throws never,
) -> void {
    own a: (other: Item) -> string lends { other.name } throws never = name;
    own b: (item: Item) -> string | null lends { item.name } throws never = name;
    own c: (item: Item) -> string throws never = name; // error
    own d: (item: Item) -> string lends { item.name } throws never = none; // error
    own e: (item: Item) -> string lends { item.name } throws never = whole; // error
    own f: (mut item: Item) -> string lends mut { mut item.name } throws never = changed;
    own g: (mut item: Item) -> string | null lends mut { mut item.name } throws never = changed; // error
    own h: (mut item: Item) -> string lends { item.name } throws never = changed; // error
}

// ─── Methods as values ───────────────────────────────────────────────────────

class Counter {
    mut count: int,

    function look(self, own by: int) -> int {
        self.count + by
    }

    function add(mut self, own by: int) -> int {
        self.count + by
    }

    function finish(own self) -> int {
        self.count
    }
}

function methods(own counter: Counter) -> void {
    own a: (own int) -> int throws never = counter.look;
    own b: mut (own int) -> int throws never = counter.add;
    own c: (own int) -> int throws never = counter.add; // error
    own d: once () -> int throws never = counter.finish;
    own e: mut () -> int throws never = counter.finish; // error
    own f: (mut Counter, own int) -> int throws never = Counter.add;
    own g: (Counter, own int) -> int throws never = Counter.add; // error
}
