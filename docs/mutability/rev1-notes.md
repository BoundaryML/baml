

&nbsp;

1. **Ownership** *(owning vs. borrowing binding)*: Does this binding **own a slot** (responsible for drop; can move/freeze), or **alias** someone else's slot for a scope?
2. **Access mutability** *(permission on the binding/place)*: May I mutate the slot reachable through this binding (`x = ...`, `x.field = ...`)?
   - Note a Swift-`inout`-style consequence in this proposal (since BAML has no explicit `&`/`*`): for a mutable **borrowing** binding `f(mut o: Order)`, `o = other` overwrites the *caller's* slot (dropping the caller's old `Order`), whereas for an immutable **owning** binding (e.g., Rust-style `let a = Order { ... }`), you can't overwrite `a` or mutate `a.field`, yet you *can* still move the value out of `a` (`return a` or `let mut b = a`) because moving transfers ownership out of the slot rather than mutating the value in place.
3. **Value mutability** *(property of the type/value)*: Does the value require a single owning slot and allow interior mutation (`Order`), or is it permanently immutable and freely shareable across multiple owning slots (`ReadOnly<Order>`, `string`, `int`)?



"storage slot" feels like the wrong abstraction to define ownership, as is described in this doc - it should be something like "which parts of the running program are allowed to modify/access/reference a place in memory"



&nbsp;

====



step 1: distill proposal into the bare minimum core

step 2 through N:

- for each baml language feature, figure out how our ownership proposal intersects with it
- what are all the different ways a new alias may be created?
  - `scope`and `spawn`
- what are all the different ways a parameter may be passed



concrete ideas

- type attribute
- copy-on-write types: `let k = cow`
- what about having generation numbers on fields? where to write to a field, you must also write to a separate int?



=====



&nbsp;

new goal: figure out `readonly` abstractions



&nbsp;

- deadlock watchdog
- livelock detection?



idea:

- what if you somehow indicate that "this is a thing i promise is done in a safe way", and the compiler extracts it into a minimal subset that is checkable, and if it's not checkable you have to say "might race"?
- something where you switch something between read-only mode and writeable mode via compare-and-swap



thoughts

- i want hints that we can use to establish compile-time guarantees ahead-of-time
- the goal is not to prevent all bugs or even most bugs, but to prevent SOME bugs
- combinatorial explosion of read-write interleavings makes it really hard to guarantee that scope/spawn's are not racing with each other
  - potential solution: all reads must be statically coupled to a "i claim read only" or "i claim the ability to write"
  - compiler can then check against RO claims and then check against RW claims



use cases for `readonly`

- feature flags



&nbsp;

bugs from lack of readonly

- lost updates (interleaved read-modify-write)
- torn read (read a write before it is done, e.g. modify `user.role`and `user.permissions`)
- container corruption (reallocate the array under a HashMap while someone iterates over it)



- **Dynamic lock sets:** Locking a `std::vector<Mutex*>` in a loop or picking a shard lock by index (`locks_[hash(k)]`).
- **Single-threaded lifecycle phases:** `Init()` / `Reset()` / `Shutdown()` methods that touch guarded fields before worker threads start or after they join.
- **Lock-expression aliasing:** If `a` and `b` point to the same object, locking `a->mu` and accessing `b->x` triggers a false positive because Clang compares lock expressions mostly syntactically.