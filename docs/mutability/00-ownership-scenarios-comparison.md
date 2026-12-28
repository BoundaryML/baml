

# Ownership & Mutability by Scenario: Rust vs. BAML vs. Blood vs. CleverLang

A concrete, code-first comparison of **9 everyday scenarios** across all four languages, showing where each language supports a pattern directly vs. requires a workaround.

**Legend:**
- ✅ **Supported** — direct, idiomatic, zero-copy (or O(1) RC)
- ⚠️ **Workaround** — compiles cleanly, but you change the API shape (index, callback, lock, clone, or extra wrapper)
- ❌ **Not Supported** — disallowed by the language's rules without redesigning the data structure

---

## Quick Scoreboard

| # | Scenario | Rust | BAML *(proposed)* | Blood | CleverLang |
|---|---|---|---|---|---|
| 1 | Return read-only ref to field of **mutable** object | ✅ `&'a T` | ⚠️ Index / callback / `ReadOnly<T>` | ✅ `-> view T from { self }` | ⚠️ Index / `(off, len)` |
| 2 | Return **mutable** ref to map entry / field (`&mut`) | ✅ `&'a mut T` | ⚠️ Callback `with_mut` / index | ⚠️ Callback / index | ⚠️ `&mut this` method / index |
| 3 | Cache hit: share big object & return nested field O(1) | ⚠️ `Arc<Order>` *(shallow)* | ✅ `ReadOnly<Order>` *(deep!)* | ⚠️ `linear Shared<Order>` *(shallow)* | ✅ `.share()` CoW *(same type)* |
| 4 | Share mixed `App { cfg, db: Mutex }` across handlers | ✅ `Arc<App>` | ✅ `ReadOnly<App>` | ⚠️ `linear Shared<App>` + `release` | ⚠️ `locked class` / split fields |
| 5 | Thaw shared object back to mutable in O(1) | ✅ `Arc::try_unwrap` | ⚠️ Must `.clone()` | ✅ `Shared.try_unwrap` | ✅ Automatic CoW (`rc == 1`) |
| 6 | Store closures / middleware in an array or struct | ✅ `Vec<Arc<dyn Fn>>` | ✅ `((Req) -> Res)[]` | ⚠️ No storable closures → `service`/`layer` | ⚠️ No storable closures → structs/enums |
| 7 | Inline callback mutating an outer local (`total += n`) | ✅ `impl FnMut` | ✅ `f: mut (T) -> void` | ✅ Inline closure | ✅ Inline template lambda |
| 8 | Concurrent fan-out reading outer mutable object | ✅ `thread::scope` | ✅ `scope { spawn { ... } }` | ✅ `scope { fork { ... } }` | ✅ `scope { spawn { ... } }` |
| 9 | Cyclic / parent-pointer mutable tree (`parent` + `children`) | ⚠️ Arena indices / `Rc<RefCell>` | ⚠️ Arena indices / `Mutex` | ⚠️ Arena indices / `Shared<Mutex>` | ⚠️ Arena indices / `locked class` |

---

## Scenario 1: Return a read-only reference to a field of a *mutable* object

> Goal: `let item = find_item(order, "sku_1")` without cloning `Item`, while `order` is still a mutable local.

### Rust — ✅ Supported (with `'a` lifetime)
```rust
fn find_item<'a>(order: &'a Order, sku: &str) -> Option<&'a Item> {
    order.items.iter().find(|it| it.sku == sku)
}
```

### Blood — ✅ Supported (with `view ... from { order }` origin)
```blood
fn find_item(order: Order, sku: str) -> Option<view Item> from { order } {
    for it in order.items {
        if it.sku == sku { return .Some(it) }
    }
    .None
}
```

### BAML — ⚠️ Workaround on mutable `Order` (✅ Supported on `ReadOnly<Order>`)
```baml
// On mutable Order: return an index OR take an inline callback (no lifetimes!)
function find_item_index(order: Order, sku: string) -> int? {
    for i in 0..order.items.len() {
        if order.items[i].sku == sku { return i }
    }
    return null
}

// On ReadOnly<Order>: ✅ O(1) zero-copy return directly!
function find_item(order: ReadOnly<Order>, sku: string) -> ReadOnly<Item>? {
    for it in order.items {
        if it.sku == sku { return it }
    }
    return null
}
```

### CleverLang — ⚠️ Workaround (index / `(offset, len)` span)
```clever
// Borrows (`&T`) are second-class and can NEVER be returned:
fun findItemIndex(order: &Order, sku: &String): U64? {
    for (i in 0u64 until order.items.len) {
        if (order.items[i].sku == sku) { return i }
    }
    null
}
```

---

## Scenario 2: Return a *mutable* reference to a map entry / field

> Goal: Look up `user` in a mutable map and mutate `user.age += 1` in place without cloning.

### Rust — ✅ Supported (`&'a mut`)
```rust
if let Some(u) = users.get_mut("ada") {
    u.age += 1;
}
```

### BAML — ⚠️ Workaround (inline `mut` callback or direct index)
```baml
// Direct indexing on built-in map/array:
users["ada"].age += 1

// Or for custom containers / absent-safe lookup — inline borrowed callback (inlines to zero overhead):
users.with_mut("ada", (mut u) -> { u.age += 1 })
```

### Blood — ⚠️ Workaround (inline `mut` callback or index)
```blood
// Blood has no `-> mut T` return either; mutate via index or callback:
Map.with_mut(mut users, "ada") { mut u => u.age += 1 }
```

### CleverLang — ⚠️ Workaround (`&mut this` helper method or key/index)
```clever
// CleverLang bans returning `&mut T`; put the update in a `&mut` method or index by key:
fun bumpAge(users: &mut Map<String, User>, key: &String) {
    // mutate in place via key lookup / method on container
}
```

---

## Scenario 3: Cache hit — share a big `Order` O(1) and return a nested field (`order.items`)

> Goal: Read `Order` from a thread-safe cache without holding the lock, then return `order.items` out of a helper function without cloning.

### BAML — ✅ Supported (deep O(1) projection, zero ceremony)
```baml
// Cache stores `Mutex<map<string, ReadOnly<Order>>>`
function get_cached_items(cache: Mutex<map<string, ReadOnly<Order>>>, k: string) -> ReadOnly<Item[]>? {
    let order = cache.with((mut m) -> m.get(k)) ?? return null
    return order.items   // ✅ O(1) RC bump on `items`; `order` can drop right here!
}
```

### Rust — ⚠️ Workaround (`Arc<Order>` is shallow)
```rust
// `Arc<Order>` only refcounts the outer `Order` — you CANNOT return `Arc<Vec<Item>>`
// from `order.items` unless you pre-wrapped `items: Arc<Vec<Item>>` inside `Order`!
struct Order { items: Arc<Vec<Item>> } // must pre-wrap every shareable field

fn get_cached_items(cache: &Mutex<HashMap<String, Arc<Order>>>, k: &str) -> Option<Arc<Vec<Item>>> {
    let order = cache.lock().unwrap().get(k)?.clone();
    Some(order.items.clone())
}
```

### Blood — ⚠️ Workaround (`linear Shared<Order>` is shallow + manual `.release()`)
```blood
// Same shallow-box limit as Rust, PLUS every caller must `.share()`, `.with(...)`, and `Shared.release`:
if Cache.get(k) is .Some(s) {
    defer std.sync.Shared.release(move s)
    let items_copy = s.with { o => o.items.clone() } // clones unless `items` was also `Shared<...>`
}
```

### CleverLang — ✅ Supported (O(1) Copy-on-Write `.share()`)
```clever
// `.share()` bumps `rc` in O(1) and keeps the exact same type (`Buf<Item>`)!
// Caveat: mutating the returned `items` later triggers a hidden copy-on-write clone.
fun getItems(order: &Order): Buf<Item> = order.items.share()
```

---

## Scenario 4: Share a mixed `App` struct (`Config` + live `Mutex<DbPool>`) across handlers

> Goal: Build `App { cfg: Config, db: Mutex<DbPool> }` once, pass it into two HTTP route handlers / tasks.

### Rust — ✅ Supported (`Arc<App>`)
```rust
struct App { cfg: Config, db: Mutex<DbPool> }

let app = Arc::new(build_app());
let a1 = app.clone();
server.get("/a", move |req| handle_a(req, &a1));
server.get("/b", move |req| handle_b(req, &app));
```

### BAML — ✅ Supported (`ReadOnly<App>`)
```baml
class App { cfg: Config, db: Mutex<DbPool> }

let app = build_app().readonly()   // `app.cfg` → ReadOnly<Config>, `app.db` → Mutex<DbPool>
server.get("/a", (req) -> handle_a(req, app))
server.get("/b", (req) -> handle_b(req, app))
```

### Blood — ⚠️ Workaround (`linear Shared<App>` + manual `share` / `release` + `layer`)
```blood
// In Blood you can't store closures in `server.get(...)` anyway; you wire `App` as a `layer`,
// or pass `linear Shared<App>` with explicit `s.share()` and `Shared.release(move s)`:
layer AppState.Live: AppState {
    let cfg: Config = build_config()
    let db: std.sync.Mutex<DbPool> = std.sync.Mutex.new(open_pool())
    defer { let _ = std.sync.Mutex.into_inner(move db) }
    ...
}
```

### CleverLang — ⚠️ Workaround (`locked class` or split handles — CoW `.share()` doesn't fit `Mutex`)
```clever
// Pure data uses `.share()` CoW; mutable shared state uses `locked class` (auto-locking methods) or `actor class`:
locked class DbHandle(var pool: DbPool) {
    fun query(sql: &String): Rows { ... }   // automatically acquires lock!
}
val cfg = buildConfig().share()
val db = DbHandle(openPool()).share()
```

---

## Scenario 5: Thaw a shared object back to mutable in O(1) (when you hold the last ref)

> Goal: Share `data` briefly; once all other holders drop it (`rc == 1`), mutate `data` in place with zero copy.

### CleverLang — ✅ Supported (automatic CoW!)
```clever
var a = Bytes()
a.push(1u8)
val b = a.share()     // rc = 2
drop(b)               // rc = 1 again!
a.push(2u8)           // ✅ mutates in place — zero copy!
```

### Rust — ✅ Supported (`Arc::try_unwrap` / `Arc::make_mut`)
```rust
let mut data: Vec<u8> = Arc::try_unwrap(shared).unwrap_or_else(|a| (*a).clone());
data.push(2);
```

### Blood — ✅ Supported (`Shared.try_unwrap`)
```blood
let mut data = match std.sync.Shared.try_unwrap(move shared) {
    .Ok(v) => v,      // ✅ O(1) when rc == 1
    .Err(s) => { defer std.sync.Shared.release(move s); s.with { v => v.clone() } }
}
```

### BAML — ⚠️ Workaround (one-way `.readonly()` → must `.clone()`)
```baml
// Because `let xs = shared.items` may have independently escaped with rc > 1,
// `shared.rc == 1` does NOT prove inner fields have rc == 1.
let copy: Order = shared.clone()   // explicit deep copy to get mutable `Order` back
copy.items.push(move new_item)
```

---

## Scenario 6: Store closures / middleware in an array or struct

> Goal: Build a dynamic middleware pipeline `handlers: ((Request) -> Response)[]` at runtime.

### BAML — ✅ Supported (first-class escaping closures)
```baml
let cfg = build_config().readonly()
let handlers: ((Request) -> Response)[] = [
    (req) -> auth_check(req, cfg),
    (req) -> rate_limit(req, cfg),
]
for h in handlers { let res = h(req) }
```

### Rust — ✅ Supported (`Vec<Arc<dyn Fn(...)>>`)
```rust
let cfg = Arc::new(build_config());
let c1 = cfg.clone();
let handlers: Vec<Arc<dyn Fn(&Request) -> Response + Send + Sync>> = vec![
    Arc::new(move |req| auth_check(req, &c1)),
    Arc::new(move |req| rate_limit(req, &cfg)),
];
```

### Blood — ⚠️ Workaround (closures cannot escape → static `service` + `layer` + `provide`)
```blood
// ❌ `Vec<|Request| -> Response>` is disallowed (closures are second-class inline-only).
// Middleware is expressed statically via `layer` + `provide`:
layer Auth: http.App needs { http.App } { ... }
layer RateLimit: http.App needs { http.App } { ... }
provide { BaseApp, Auth, RateLimit } { serve() }
```

### CleverLang — ⚠️ Workaround (closures cannot be stored → callable structs / `enum` dispatch)
```clever
// ❌ Lambdas are zero-cost template params only — cannot be stored in a `Buf` or field.
// Model dynamic pipelines as an `enum` of handler configs + a `when` dispatcher:
enum Middleware { Auth(cfg: Config), RateLimit(maxRps: U64) }
```

---

## Scenario 7: Inline callback mutating an outer local variable

> Goal: `let total = 0; for_each(nums, (n) -> total += n)` with zero heap allocation and zero `Mutex`.

### Rust — ✅ Supported (`impl FnMut`)
```rust
fn for_each<T>(xs: &[T], mut f: impl FnMut(&T)) { for x in xs { f(x); } }
let mut total = 0;
for_each(&nums, |n| total += *n);
```

### BAML — ✅ Supported (borrowed `f: mut (T) -> void`)
```baml
function for_each<T>(xs: T[], f: mut (T) -> void) { for x in xs { f(x) } }
let total = 0
for_each(nums, (n) -> { total += n })
```

### Blood — ✅ Supported (second-class inline closure)
```blood
fn for_each<T>(xs: Vec<T>, f: |T| -> ()) { for x in xs { f(x) } }
let total = 0u64
for_each(nums) { n => total += n }
```

### CleverLang — ✅ Supported (inline template lambda)
```clever
fun forEach<T>(xs: &Buf<T>, f: (&T) -> Unit) { for (i in 0u64 until xs.len) { f(xs[i]) } }
var total = 0u64
forEach(nums) { n -> total = total +% n }
```

---

## Scenario 8: Structured fan-out reading an outer mutable object across concurrent tasks

> Goal: Spawn N concurrent tasks that read `order` (still mutable!) without cloning or wrapping in `Arc`/`ReadOnly`.

### Rust — ✅ Supported (`std::thread::scope`)
```rust
std::thread::scope(|s| {
    for url in &urls {
        s.spawn(|| fetch(url, &order));   // borrows `&order` across threads safely
    }
});
```

### BAML — ✅ Supported (`scope { spawn { ... } }`)
```baml
scope with Timeout(10s), ConcurrencyLimit(8) {
    let tasks = []
    for url in urls {
        tasks.push(spawn { fetch(url, order) })   // borrows `order` read-only!
    }
    baml.future.all(move tasks)
}
```

### Blood — ✅ Supported (`scope { fork { ... } }`)
```blood
scope {
    let t1 = fork { fetch(url1, order) }   // borrows `order` read-only!
    let t2 = fork { fetch(url2, order) }
    (t1.join()?, t2.join()?)               // linear `Task`s must be joined
}
```

### CleverLang — ✅ Supported (`suspend fun` + `scope { spawn { ... } }`)
```clever
scope {
    val t1 = spawn { fetch(url1, order) }  // borrows `order` safely within `scope`
    val t2 = spawn { fetch(url2, order) }
    (t1.await(), t2.await())
}
```

---

## Scenario 9: Cyclic / parent-pointer mutable graph (`Node { parent, children }`)

> Goal: A mutable tree where every child can reach and mutate its parent (DOM, UI tree, game scene graph).

### All 4 Languages — ⚠️ Workaround (Arena + Integer Indices, or Lock Handles)

**None** of Rust, BAML, Blood, or CleverLang allows direct mutable cyclic pointers (`class Node { parent: Node?, children: Node[] }`), because single-owner mutability enforces a strict ownership tree. All four solve it the exact same way — an **arena array + integer IDs** (or `Mutex` / `locked class` handles):

```baml
// Idiomatic in ALL four languages (shown in BAML):
class Node {
    label: string
    parent: int?        // index into `tree.nodes`
    children: int[]     // indices into `tree.nodes`
}

class Tree {
    nodes: Node[]
}
```

- **Rust:** `Vec<Node>` + `usize` indices (or `slotmap` / `Rc<RefCell<Node>>` with `Weak`).
- **BAML:** `Node[]` + `int` indices (or `Mutex<Node>` handles).
- **Blood:** `Vec<Node>` + `u64` indices (or `Shared<Mutex<Node>>`).
- **CleverLang:** `Buf<Node>` + `U64` indices (or `locked class` handles).

---

## Bottom-Line Pattern

Look across all 9 scenarios:
- **Rust** is the only one with ✅ on **Scenarios 1 & 2** (returning `&'a T` and `&'a mut T`) — and pays for it with the full `'a` lifetime system.
- **Blood** gets ✅ on **Scenario 1** (`-> view T from { self }`) — and pays for it with origin tracking, `linear Shared<T>`, and banning storable closures (**Scenario 6**).
- **CleverLang** gets ✅ on **Scenarios 3 & 5** via Copy-on-Write `.share()` with zero lifetimes — and trades away storable closures (**Scenario 6**), mixed `Mutex` sharing (**Scenario 4**), and runtime reflection.
- **BAML** gets ✅ on **Scenarios 3, 4, 6, 7, 8** (deep `ReadOnly<T>`, mixed `ReadOnly<App>`, first-class closures, inline callbacks, structured `scope`) with **zero lifetimes and zero `linear` types** — trading away only **returning borrows from mutable containers (Scenarios 1 & 2)** and **O(1) thawing (Scenario 5)**.
