# `ReadOnly<T>` Covariance & Class-Wrapper Soundness Analysis

> Companion note to [`00-mutability-and-ownership-design.md`](./00-mutability-and-ownership-design.md) and [`01-soundness-surface-and-counterexamples.md`](./01-soundness-surface-and-counterexamples.md).
> Analyzes how covariance of `ReadOnly<T>` values interacts with BAML's current design and prototype implementation, and what changes if `ReadOnly<T>` is defined as a nominal class (e.g., `A<ReadOnly<B>>` vs. `A<B>`).

---

## Summary

There are two distinct layers to the `ReadOnly<T>` covariance soundness problem:

1. **Live soundness bugs in the current proposal & prototype:** Even restricted to `ReadOnly<T[]>` and `ReadOnly<map<K, V>>`, covariance of `ReadOnly` already breaks **type safety** and **`ReadOnly` immutability** when combined with BAML's reified runtime container tags (`ArrayObject.ty`, `MapObject.value_ty`), `.clone()` (`deep_copy`), `ReadOnly` erasure at runtime, and interface auto-satisfaction.
2. **Unsoundness when generalizing covariance to generic classes (`ReadOnly<A<T>>`, `A<ReadOnly<B>>` vs. `A<B>`, or `class ReadOnly<+T>`):** Because `ReadOnly<Mutex<T>> == Mutex<T>` (interior mutability) and `ReadOnly<(T) -> void> == (T) -> void` (contravariant positions), `ReadOnly<A<T>>` cannot blindly be covariant in `T`, and mutable `A<T>` can never be covariant between `A<B>` and `A<ReadOnly<B>>` in either direction.

---

## 1. Live Bug: `ReadOnly<Dog[]>` Covariance + `.clone()` + Reified Runtime Tags → Type Confusion

The current proposal specifies both:

- **Covariance:** `ReadOnly<Dog[]>` coerces to `ReadOnly<(Dog | Cat)[]>` with **zero runtime box / conversion** (`baml_compiler2_hir_ty/src/infer.rs:5712-5716`, `baml_type/src/normalize.rs:2663-2667`).
- **Cloning:** `.clone()` on `ReadOnly<T>` invokes `baml.deep_copy` and strips outer `ReadOnly`, returning a fresh mutable `T` (`baml_compiler2_hir_ty/src/infer.rs:7996-8010`).

In `bex2_runtime`, `ArrayObject` stores a reified element type tag `(*obj).ty`, which `deep_copy_shallow` copies verbatim (`bex2_runtime/src/ops.rs:8458-8462`), and runtime `is` / `match` checks in O(1) without scanning elements (`bex2_runtime/src/ops.rs:5429-5439`):

```baml
class Dog { bark: string }
class Cat { meow: string }

function type_confusion_via_covariant_readonly() {
    // 1. Runtime ArrayObject has reified header tag `ty = Dog`
    let dogs: ReadOnly<Dog[]> = [Dog { bark: "woof" }].readonly();

    // 2. Legal by proposal's covariance rule (zero runtime conversion -> header STILL says `Dog`!)
    let pets: ReadOnly<(Dog | Cat)[]> = dogs;

    // 3. `.clone()` returns mutable `(Dog | Cat)[]`, but `deep_copy` copies header `ty = Dog`!
    let mut_pets: (Dog | Cat)[] = pets.clone();

    // 4. Legal at static type `(Dog | Cat)[]`: push a `Cat` into an array tagged `Dog[]`!
    mut_pets.push(Cat { meow: "meow" });

    // 5. Runtime `is Dog[]` checks `(*arr).ty == Dog` in O(1) -> returns TRUE!
    let u: unknown = mut_pets;
    if let bad_dogs: Dog[] = u {
        print(bad_dogs[1].bark);   // 💥 TYPE CONFUSION: `bad_dogs[1]` is actually a `Cat`!
    }
}
```

**Map variant:** The exact same exploit applies to `ReadOnly<map<string, Dog>>` → `ReadOnly<map<string, Dog | Cat>>` → `.clone()` → `m["k"] = Cat { ... }` → `u is map<string, Dog>`, because `deep_copy_shallow` copies `(*obj).value_ty` verbatim (`bex2_runtime/src/ops.rs:8478`) and `is_type_realized` checks `(*map).value_ty` in O(1) (`bex2_runtime/src/ops.rs:5440-5458`).

---

## 2. Live Bug: `A<ReadOnly<B>>` Laundered into `A<B>` via `ReadOnly` Erasure

Because `ReadOnly<T>` is erased at runtime (`erase_readonly` in `baml_type/src/runtime_ty.rs:300-306`), `Box<ReadOnly<Order>>` and `Box<Order>` (likewise `ReadOnly<Order>[]` and `Order[]`) carry the **exact same runtime type tag**.

Meanwhile, the anti-laundering guard in `baml_compiler2_hir_ty/src/infer.rs:5488-5495` only rejects *top-level* `ReadOnly<_>` (or unions directly containing `ReadOnly<_>`) from widening to `unknown`, not containers parameterized by `ReadOnly<B>`:

```baml
class Order { items: string[] }
class Box<T> { value: T }

function launder_nested_readonly() {
    let ro: ReadOnly<Order> = Order { items: ["frozen"] }.readonly();
    let ro_alias = ro;                       // RC=2; shared across tasks

    // Outer type is `Box`, not `ReadOnly` -> allowed to widen to `unknown`!
    let b: Box<ReadOnly<Order>> = Box { value: ro };
    let u: unknown = b;

    // Runtime tag of `b` is `Box<Order>` (ReadOnly was erased!) -> matches!
    if let mut_b: Box<Order> = u {
        mut_b.value.items.push("pwned");     // 💥 mutates `ro_alias`!
    }
}
```

The same bypass works with arrays:
```baml
let xs: ReadOnly<Order>[] = [ro];
let u: unknown = xs;                         // outer type is `List`, not `ReadOnly`
if let mut_xs: Order[] = u {                 // runtime tag is `Order[]` -> matches!
    mut_xs[0].items.push("pwned");           // 💥 mutates `ro_alias`!
}
```

### Related live bypass: `ReadOnly<Dog[]>` covariance + interface auto-satisfaction

Combining `ReadOnly<T[]>` covariance (`infer.rs:5712`) with `ReadOnly<T>` auto-satisfying read-only interfaces (`infer.rs:5733-5739`, `normalize.rs:2679-2682`) also strips `ReadOnly`:

```baml
interface Named {
    function name(self) -> string;
}
class Dog {
    name: string,
    toys: string[],
    implements Named {
        function name(self) -> string { self.name }
    }
}

function strip_readonly_via_covariant_iface() {
    let ro_dogs: ReadOnly<Dog[]> = [Dog { name: "rex", toys: [] }].readonly();
    let ro_copy = ro_dogs;

    // 1. Covariance: ReadOnly<Dog[]> <: ReadOnly<Named[]>
    let ro_nameds: ReadOnly<Named[]> = ro_dogs;

    // 2. Projection gives ReadOnly<Named>, which auto-coerces to `Named` (ReadOnly stripped!)
    let n: Named = ro_nameds[0];

    // 3. Runtime tag is `Dog` -> narrows to mutable `Dog`!
    if let d: Dog = n {
        d.toys.push("pwned");                // 💥 mutates `ro_copy[0].toys`!
    }
}
```

---

## 3. Why `ReadOnly<A<T>>` Cannot Be Covariant in `T` for Generic Classes

In BAML's design, `ReadOnly<Mutex<T>> == Mutex<T>` (and similarly for `Channel<T>` and other interior-mutable handles), and `ReadOnly<(T) -> void> == (T) -> void`. Therefore, wrapping a generic class `A<T>` in `ReadOnly<...>` does **not** make every use of `T` read-only or covariant:

```baml
class Dog { bark: string }
class Cat { meow: string }

class SharedCell<T> {
    inner: Mutex<T>,
}

class Handler<T> {
    on_event: (T) -> void,
}

function unsound_covariant_generic_readonly() {
    // A. Interior mutability (`Mutex<T>`)
    let dog_cell: ReadOnly<SharedCell<Dog>> =
        SharedCell { inner: Mutex.new(Dog { bark: "woof" }) }.readonly();

    // If `ReadOnly<A<T>>` were covariant in `T`:
    let pet_cell: ReadOnly<SharedCell<Dog | Cat>> = dog_cell;

    // `pet_cell.inner` projects to `Mutex<Dog | Cat>` (still mutable!):
    pet_cell.inner.with((mut p) -> {
        p = Cat { meow: "meow" };
    });

    dog_cell.inner.with((d) -> {
        print(d.bark);   // 💥 TYPE CONFUSION: `d` is actually a `Cat`!
    });

    // B. Contravariant function field (`(T) -> void`), even with zero Mutex:
    let dog_h: ReadOnly<Handler<Dog>> = Handler {
        on_event: (d: Dog) -> { print(d.bark) },
    }.readonly();
    let pet_h: ReadOnly<Handler<Dog | Cat>> = dog_h;
    pet_h.on_event(Cat { meow: "meow" });    // 💥 calls `(Dog) -> void` with a `Cat`!
}
```

---

## 4. Why `A<ReadOnly<B>>` vs. `A<B>` Cannot Be Covariant in Either Direction

For any mutable generic container or class `A<T>` (such as `Box<T>` or `T[]`), neither `A<B> <: A<ReadOnly<B>>` nor `A<ReadOnly<B>> <: A<B>` is sound:

```baml
class Order { items: string[] }
class Box<T> { value: T }

// Direction 1: Suppose `Box<Order> <: Box<ReadOnly<Order>>`
function overwrite(mut b: Box<ReadOnly<Order>>, shared: ReadOnly<Order>) {
    b.value = shared;
}
function break_dir1() {
    let my_box: Box<Order> = Box { value: Order { items: ["private"] } };
    let ro: ReadOnly<Order> = Order { items: ["frozen"] }.readonly();
    let ro_alias = ro;                     // RC=2, shared across tasks

    overwrite(mut my_box, ro);             // writes shared `ro` into `my_box: Box<Order>`
    my_box.value.items.push("pwned");      // 💥 mutates `ro_alias`!
}

// Direction 2: Suppose `Box<ReadOnly<Order>> <: Box<Order>`
function break_dir2() {
    let ro: ReadOnly<Order> = Order { items: ["frozen"] }.readonly();
    let ro_alias = ro;
    let ro_box: Box<ReadOnly<Order>> = Box { value: ro };

    let mut_box: Box<Order> = ro_box;
    mut_box.value.items.push("pwned");     // 💥 mutates `ro_alias` directly!
}
```

---

## 5. Implications of Defining `ReadOnly<T>` as an Actual Class (`class ReadOnly<T>`)

If `ReadOnly<T>` is defined as a regular nominal class rather than a built-in deep type qualifier:

- **Default invariance (`baml_type/src/normalize.rs:2652-2658`):** All BAML classes are invariant in their type arguments. A plain `class ReadOnly<T>` loses:
  - `ReadOnly<Dog> <: ReadOnly<Dog | Cat>` and `ReadOnly<Dog[]> <: ReadOnly<(Dog | Cat)[]>`
  - Idempotency (`ReadOnly<ReadOnly<T>> == ReadOnly<T>`)
  - Distribution over unions (`ReadOnly<A | B> == ReadOnly<A> | ReadOnly<B>`)
  - No-op collapse on shared/primitive types (`ReadOnly<int> == int`, `ReadOnly<Mutex<T>> == Mutex<T>`)
- **If given declaration-site covariance (`class ReadOnly<+T>`):** Adding covariance to a `ReadOnly` class does **not** solve the soundness problems above. Soundness still requires all three of:
  1. **Reified `ReadOnly` in runtime type tags** (or forbidding any type containing `ReadOnly` anywhere inside from widening to `unknown` / non-`ReadOnly` interfaces) — to block [Section 2](#2-live-bug-areadonlyb-laundered-into-ab-via-readonly-erasure).
  2. **Static-type re-tagging on `.clone()` / `deep_copy`** (passing the target static `TypeObject` to `deep_copy` so cloning `ReadOnly<(Dog | Cat)[]>` allocates an array tagged `(Dog | Cat)[]`, not copying `(*obj).ty == Dog`) — to block [Section 1](#1-live-bug-readonlydog-covariance--clone--reified-runtime-tags--type-confusion).
  3. **Per-parameter variance checking on generic classes** (verifying that `T` never occurs inside `Mutex<T>`, `Channel<T>`, or contravariant function parameter positions before treating `ReadOnly<A<T>>` as covariant in `T`) — to block [Section 3](#3-why-readonlyat-cannot-be-covariant-in-t-for-generic-classes).
