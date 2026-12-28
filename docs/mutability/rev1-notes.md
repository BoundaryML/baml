

&nbsp;

1. **Ownership** *(owning vs. borrowing binding)*: Does this binding **own a slot** (responsible for drop; can move/freeze), or **alias** someone else's slot for a scope?
2. **Access mutability** *(permission on the binding/place)*: May I mutate the slot reachable through this binding (`x = ...`, `x.field = ...`)?
   - Note a Swift-`inout`-style consequence in this proposal (since BAML has no explicit `&`/`*`): for a mutable **borrowing** binding `f(mut o: Order)`, `o = other` overwrites the *caller's* slot (dropping the caller's old `Order`), whereas for an immutable **owning** binding (e.g., Rust-style `let a = Order { ... }`), you can't overwrite `a` or mutate `a.field`, yet you *can* still move the value out of `a` (`return a` or `let mut b = a`) because moving transfers ownership out of the slot rather than mutating the value in place.
3. **Value mutability** *(property of the type/value)*: Does the value require a single owning slot and allow interior mutation (`Order`), or is it permanently immutable and freely shareable across multiple owning slots (`ReadOnly<Order>`, `string`, `int`)?



"storage slot" feels like the wrong abstraction to define ownership, as is described in this doc - it should be something like "which parts of the running program are allowed to modify/access/reference a place in memory"



### **The 3 Axes**

1. **Value Mutability *(Whole-program, forever — property of the value/type)***
   - *Can **any** part of the program **ever** mutate the contents of this value?*
   - **Mutable value** (`Order`, `T[]`): Its contents can change over time, so the program enforces single-writer discipline and forbids unbounded aliasing.
   - **Immutable value** (`ReadOnly<Order>`, `string`, `int`, or an `immutable class`): Permanently frozen across the whole program forever, so any task, struct, or cache can freely retain a reference to it indefinitely.
2. **Local Access Permission *(Right here — property of this name/handle)***
   - *Is **this** code allowed to write through* `x`*?*
   - **Read-only:** Cannot reassign `x = ...` or mutate `x.field = ...` through `x`.
   - **Read-write:** Allowed to write through `x` — can reassign `x = ...` (changing *which* value is at that place), and if Axis 1 is Mutable, can mutate `x.field = ...` in place.
   - *(This is the single axis that answers "can I mutate through this name?" — whether* `x` *is owned or borrowed.)*
3. **Scope of Authority *(Cross-scope — unbounded vs. temporarily lent)***
   - *Does **this** code hold independent authority over access to this place/value, or was access only lent temporarily by an enclosing scope that will reclaim control?*
   - **Independent ("Owned"):** No enclosing scope is waiting to reclaim access. This code controls the value's future — it can retain it arbitrarily long, transfer authority elsewhere (`move`/`return`), or (if Mutable) permanently freeze it (`.readonly()`).
   - **Scoped ("Borrowed"):** An enclosing scope (caller, loop, `scope` block) retains ultimate authority and has only lent access for a bounded lexical duration:
     - *Scoped + Read-only:* Multiple parts of the program may read concurrently; **nobody** (including the lender) may write until the scope ends.
     - *Scoped + Read-write:* **Only** this scope may read or write; the lender is suspended until the scope ends.



====



step 1: distill proposal into the bare minimum core

step 2 through N:

- for each baml language feature, figure out how our ownership proposal intersects with it
- what are all the different ways a new alias may be created?
  - `scope`and `spawn`
- what are all the different ways a new 