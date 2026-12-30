# Ownership in BAML: own, borrow, loan

Every value has **one owner**. Everyone else **borrows** it, for a stretch of code you can see. A function that hands back a borrow **loans** it, and its signature says what it loaned from. Those three words replace `let`, and there is no lifetime syntax.

This is a design, not a shipped feature. The keywords `own`, `borrow`, `loan` and `drop` are placeholders. The design walkthrough covered sections 1 to 8. Sections 9 and 10 take the closures and tasks of the earlier draft and rebuild them on the same rules. They still need a decision from the team. So does cleanup after a loan in section 4, which came later.

## The whole model

| You write | It means | Others, meanwhile |
| --- | --- | --- |
| `own x = ...` | `x` is the owner. It can read, change, and give the value away. | nobody else has it |
| `borrow x = ...` | `x` can look at someone else's value | may look, may not change it |
| `borrow mut x = ...` | `x` can look at it and change it | may not touch it |
| `loan x` | end this function, and hand a borrow to my caller | locked as the signature says |
| `defer { ... }` | run this at the end, after any loan is over | |
| `drop x` | `x` is finished, here | get their access back |

Six rules carry everything below.

1. **One owner.** A value sits in one place: a variable, a field, or an array slot.
2. **Many looks or one change.** While something is borrowed, either everyone may look or exactly one name may change it.
3. **A borrow can't be kept.** It can't go into an owned value, an array, or an owned return.
4. **A borrow never outlives what it borrows from.** The compiler tracks this as the borrow's **sources**.
5. **Signatures tell the truth.** `mut`, `own` and `loans { ... }` are everything a caller needs to know.
6. **Fields are frozen unless marked `mut`.** This holds all the way down.

The examples build a space program for lambs. They share these two classes. `fuel` and `spare` are lists of barrels.

```baml
class Lamb {
  mut name: string
}

class Rocket {
  mut crew: Lamb[]
  name: string

  function new(own lamb: Lamb) -> Rocket {
    Rocket { crew: [lamb], name: "Baa-pollo 11" }
  }

  function headcount(self) -> int {
    self.crew.length()
  }

  function rename(mut self, index: int, name: string) -> void {
    self.crew[index].name = name;
  }

  function seat(mut self, index: int) -> Lamb loans { mut self.crew } {
    loan self.crew[index]
  }
}
```

---

## 1. One owner

**The idea.** The scope that declares a value owns it. The owner can always change it. When the owner goes away, so does the value. You own the *binding*: ownership is never part of a type.

**Simplest form.**

```baml
own fuel = [1, 2, 3];
fuel.push(4);                     // the owner can change it
```

**You want a second name for it.** Giving it to another owner ends the first name.

```baml
own spare = fuel;
print(fuel);                      // error: `fuel` was given to `spare`
```

**You want to keep both.** Make a second value.

```baml
own spare = fuel.copy();
fuel.push(1);                     // ok: two separate lists
```

**You want numbers and strings to just work.** They do. They can't be changed in place, so they copy silently.

```baml
own stage = 5;
own next = stage;
print(stage);                     // ok
```

**You want to put a value inside another one.** The literal takes it.

```baml
own rocket = Rocket { crew: [lamb], name: "Baa-pollo 11" };
print(lamb);                      // error: `lamb` was given to `rocket`
```

**You want to give a value away on only some paths.** After the paths meet, the name is dead. Only running the program tells whether the `if` was taken. If it was, `spare` owned the list and discarded it at the closing `}`.

```baml
if (stage > 3) {
  own spare = fuel;
}
print(fuel);                      // error: `fuel` may have been given away
```

**You only wanted a second name inside the `if`.** Borrow it. The borrow ends at the `}`, so `fuel` is whole again.

```baml
if (stage > 3) {
  borrow spare = fuel;
  print(spare);
}
print(fuel);                      // ok
```

**You want two owners of one value.** **Not possible.** Borrow it (section 3), or share it in a `Mutex` (section 10).

---

## 2. Passing to a function

**The idea.** A parameter says what the function will do to your value: look at it, change it, or keep it.

| Parameter | The function may | Afterwards you |
| --- | --- | --- |
| `rocket: Rocket` | look | still have it |
| `mut rocket: Rocket` | change it | still have it, changed |
| `own rocket: Rocket` | do anything, including keep it | don't have it |

**Simplest form.** A bare parameter is a look.

```baml
function roll_call(rocket: Rocket) -> int {
  rocket.headcount()
}

own heads = roll_call(rocket);
rocket.rename(0, "Baaz");         // ok: `rocket` is still yours
```

**You want the function to keep the value.** Write `own` in the signature and at the call, so both sides show it.

```baml
own lamb = Lamb { name: "Dolly" };
own rocket = Rocket.new(own lamb);
print(lamb);                      // error: `lamb` was given to `Rocket.new`
```

**You forgot `own` in the signature.** Then you only have a look, and a look can't be put inside a new value.

```baml
function new_rocket(lamb: Lamb) -> Rocket {
  Rocket { crew: [lamb], name: "Baa-pollo 11" }  // error: `lamb` is borrowed, not owned
}
```

**You forgot `own` at the call.**

```baml
own rocket = Rocket.new(lamb);    // error: `Rocket.new` keeps `lamb`, write `own lamb`
```

**You want the function to change your value.** Write `mut` in both places.

```baml
function refuel(mut fuel: int[]) -> void {
  fuel.push(0);
}

refuel(mut fuel);
print(fuel);                      // ok
```

**You want to call a method that changes the object.** The method says `mut self`. The receiver needs no mark, but you must be allowed to change it.

```baml
rocket.rename(0, "Baaz");         // ok: you own `rocket`
```

**You want to change something you were only lent.** **Not possible.** Ask for `mut` in the signature.

```baml
function tourist(rocket: Rocket) -> void {
  rocket.rename(0, "Woolly");     // error: `rename` needs `mut rocket`
}
```

**You want to pass one value twice, once for change.** **Not possible.**

```baml
function top_up(mut to: int[], from: int[]) -> void {
  to.push(from.length());
}

top_up(mut fuel, fuel);           // error: `fuel` is lent for change in the same call
```

Arguments are worked out before anything is lent, and the receiver is looked up last. So this is fine.

```baml
fuel.push(fuel.length());         // ok
```

---

## 3. Borrowing

**The idea.** `borrow` gives a name to something you don't own. It lasts until `drop` or the end of the block, and it locks what it points at.

**Simplest form.**

```baml
borrow crew = rocket.crew;
print(crew.length());
```

**You want to look from several places.** Looks stack.

```baml
borrow a = rocket.crew;
borrow b = rocket.crew;
print(a, b, rocket.crew);         // ok: everyone is only looking
```

**You want to change something you borrowed.** Say `borrow mut`. While it is open, nobody else can even look.

```baml
borrow mut lamb = rocket.crew[0];
lamb.name = "Baaz";
print(rocket.crew);               // error: `rocket.crew` is lent to `lamb` for change
print(lamb);
```

**You want to use the rest of the object meanwhile.** Class fields lock separately.

```baml
borrow mut lamb = rocket.crew[0];
print(rocket.name);               // ok: a different field
print(lamb);
```

**You want to call a method on the object meanwhile.** A method borrows the whole object, so it waits.

```baml
borrow mut lamb = rocket.crew[0];
print(rocket.headcount());        // error: `headcount` looks at all of `rocket`
print(lamb);
```

**You want access back sooner.** `drop` the borrow.

```baml
borrow mut lamb = rocket.crew[0];
drop lamb;
print(rocket.crew);               // ok
```

**You want two elements of one array for change.** **Not possible** by index: the compiler treats an array as one thing. Use a method that proves they differ, such as `fuel.swap(i, j)`.

```baml
borrow mut a = rocket.crew[0];
borrow mut b = rocket.crew[1];    // error: `rocket.crew` is lent to `a` for change
```

**You want to take the value out through a borrow.** **Not possible.** It would leave a hole, or a second owner. Remove it, or copy it.

```baml
own lamb = rocket.crew[0];        // error: `rocket.crew` still owns it
own gone = rocket.crew.remove(0);  // ok: the array gives it up
```

**You want to give away something while it is borrowed.** **Not possible.**

```baml
borrow crew = rocket.crew;
own other = rocket;               // error: `rocket.crew` is lent to `crew`
```

---

## 4. Loaning from a function

**The idea.** A function can return only what it owns. To hand back a piece of an argument, it **loans** it. Picture the function's body written out at the call: the caller gets that exact place.

**`loan` ends the function, like `return`.** Nothing after it runs. Only the cleanup waits: the function's own values and its `defer` blocks stay until the caller is done with the loan.

**Every loan starts as a borrow.** `loan self.crew[index]` is short for borrowing the place and then loaning the borrow. You can loan only what you could borrow, in the mode the clause promises. So a frozen field can't leave through a `mut` clause.

**Simplest form.** `loans { ... }` in the signature lists what stays locked.

```baml
class Hangar {
  mut crew: Lamb[]
  name: string

  function seat(self, index: int) -> Lamb loans { self.crew } {
    loan self.crew[index]
  }
}
```

**You want to return the piece without `loan`.** **Not possible.** Returning means giving it away.

```baml
function captain(rocket: Rocket) -> Lamb {
  rocket.crew[0]                  // error: `rocket.crew` still owns it, use `loan`
}
```

**You want the caller to be able to change it.** Loan it as `mut`. That needs a `mut` parameter.

```baml
borrow mut lamb = rocket.seat(0);  // `seat` loans { mut self.crew }
lamb.name = "Baaz";               // ok
```

**You want to know what is locked while you hold it.** Read the signature. The clause decides what is locked. Your own `borrow` or `borrow mut` decides only what *you* may do.

```baml
borrow lamb = rocket.seat(0);     // `seat` loans { mut self.crew }
print(rocket.name);               // ok: `name` isn't in the clause
print(rocket.crew);               // error: `rocket.crew` is on loan for change
drop lamb;
print(rocket.crew);               // ok
```

**You want to change through a plain `borrow`.** **Not possible,** even when the loan would allow it.

```baml
borrow lamb = rocket.seat(0);
lamb.name = "Baaz";               // error: `lamb` was borrowed without `mut`
```

**You want to loan one of two things.** List both. The caller can't know which came back, so both are locked.

```baml
function lighter<T>(a: T[], b: T[]) -> T[] loans { a, b } {
  if (a.length() < b.length()) {
    loan a
  } else {
    loan b
  }
}

borrow x = lighter(fuel, spare);
spare.push(1);                    // error: `spare` is on loan to `x`
print(x);
```

**You left a source out of the clause.**

```baml
function pick(a: int[], b: int[]) -> int[] loans { a } {
  if (a.length() < b.length()) {
    loan a
  } else {
    loan b                        // error: `b` isn't in `loans { a }`
  }
}
```

**You want to pass on a loan you were given.** Loan it again. The clause names your own parameter.

```baml
function captain(mut rocket: Rocket) -> Lamb loans { mut rocket.crew } {
  loan rocket.seat(0)
}
```

**You want to loan something you made here.** Loan it. The value stays alive until the caller is done, then goes away. The clause is empty, because nothing of the caller's is locked.

```baml
function make() -> int[] loans { } {
  own out = [1, 2];
  loan out                        // ok: `out` waits for the caller
}

borrow x = make();
print(x);
own y = make();                   // error: this is a borrow, it can't be kept
```

If the caller should keep it, return it instead. An `own` parameter works the same way: it is yours, so you can loan it, and it never goes in the clause.

**You want to clean up after the caller is done.** Use `defer`. It runs when the caller's borrow ends, at `drop` or at the end of the block.

```baml
class Hatch {
  mut open: bool
  mut crew: Lamb[]
}

function spacewalk(mut hatch: Hatch) -> mut Lamb[] loans { mut hatch } {
  hatch.open = true;
  defer { hatch.open = false; }
  loan hatch.crew
}

own hatch = Hatch { open: false, crew: [lamb] };
borrow mut outside = spacewalk(mut hatch);  // the hatch is open
outside[0].name = "Baaz";
drop outside;                     // the `defer` runs here
print(hatch.open);                // false
```

**You want to know what a `defer` may touch.** Anything the function could, as long as the clause lists it. It runs later, so the caller has to keep that place untouched until then.

```baml
class Hatch {
  mut open: bool
  mut crew: Lamb[]
}

function spacewalk(mut hatch: Hatch) -> mut Lamb[] loans { mut hatch.crew } {
  hatch.open = true;
  defer { hatch.open = false; }   // error: this runs after the loan ends, add `mut hatch.open` to `loans`
  loan hatch.crew
}
```

**You want to know the order.** Everything runs in reverse. The caller's borrow ends first. Then the function's names end and its `defer` blocks run, last one first. A `defer` can use every name declared above it. It can't `loan`, and it can't start a task without its own `scope`.

```baml
function tank() -> mut int[] loans { } {
  own barrels = [1, 2];
  defer { print(barrels); }       // 2nd: `barrels` is still here
  defer { barrels.push(3); }      // 1st
  loan barrels
}                                 // 3rd: `barrels` goes away
```

**You want to use a loan without naming it.** It ends as soon as the call it was passed to is done. If that call loans it on, it lasts as long as the new loan.

```baml
print(make());                    // over when `print` returns
borrow x = lighter(make(), spare);  // over when `x` is
```

**You are holding another function's loan when you `loan`.** Its cleanup may still have to run, and you can't see whether it does. So it counts as part of your own cleanup: `drop` it first, or list what it holds.

```baml
function headline(mut rocket: Rocket, fuel: int[]) -> int[] loans { fuel } {
  borrow lamb = rocket.seat(0);
  print(lamb);
  loan fuel                       // error: `lamb` ends after the loan, drop it or add `mut rocket.crew` to `loans`
}
```

**You want the compiler to work the clause out.** Later, perhaps. The body has everything needed. The clause stays the source of truth, because errors and callers are checked against the signature alone.

---

## 5. How long things live

**The idea.** Two sentences replace lifetimes.

- **What an object owns lives exactly as long as the object.**
- **What an object borrows must outlive the object.**

So an object may never outlive something it borrowed. Every borrow has **sources**: the places it came from. A source can't be changed, given away, or dropped until the borrow is gone. Sources add up through every step, so loaning a local borrow passes on where it came from.

**Simplest form.**

```baml
own a = [1];
own b = [2];
borrow x = lighter(a, b);         // sources of `x`: a, b
borrow y = x;                     // sources of `y`: x, and so a, b
drop a;                           // error: `a` is on loan to `x`
print(y);
```

**You want a borrow to leave the block its source lives in.** **Not possible.** A block has no `loan`, so nothing in it waits.

```baml
borrow x = {
  own t = [1, 2];
  borrow y = t;
  y                               // error: `t` ends here
};
```

**You want to end a borrow that something else depends on.** End the dependent one first. If a borrow is dropped on only one path, its name is dead after the paths meet, and the lock stays until the block ends.

```baml
borrow x = rocket.crew;
borrow y = x;
drop x;                           // error: `x` is lent to `y`
print(y);
```

**You want to replace a whole object while part of it is borrowed.** **Not possible.** Replacing it changes every part.

```baml
borrow crew = rocket.crew;
rocket = Rocket { crew: [], name: "Ewe-ston" };  // error: `rocket.crew` is lent to `crew`
```

**You want to point an existing borrow at something else.** **Not possible.** Sources are fixed when the borrow is made. That is what lets the compiler do without lifetime names. Assigning to a `borrow mut` changes the thing it points at.

```baml
borrow mut r = fuel;
r = [9];                          // changes `fuel` itself
drop r;
print(fuel);                      // [9]
```

**You want to throw or return an error that holds a borrow.** **Not possible.** A thrown value leaves every scope, so it must be owned. If a value may have been given away before the throw, it is dead in the `catch`.

---

## 6. What a class says about itself

**The idea.** A class says which fields can change after construction. Everything else is frozen, for everyone, including the owner. A frozen field freezes everything inside it.

**Simplest form.**

```baml
class Zip<T, U> {
  first: T[]
  second: U[]
  mut curr: int
}
```

**You want to change a field.** It needs `mut` on the field, and you need to be allowed to change the object.

```baml
own z = Zip { first: [1], second: [2], curr: 0 };
z.curr += 1;                      // ok
z.first.push(3);                  // error: `first` is frozen
```

**You want to replace a frozen field.** **Not possible.** Replace the whole object.

```baml
rocket.name = "Ewe-ston";         // error: `name` is frozen
```

**You want to loan a frozen field for change.** **Not possible.** Every `mut` place in a `loans` clause must be made of `mut` fields.

**You want to know what to make public.** Only `mut` fields need care. A frozen field can't be broken from outside.

---

## 7. Views: objects made of borrows

**The idea.** An object normally owns its fields. An object built under `borrow` may borrow them instead. That is a **view**. Nobody owns a view. It borrows from everything put into it, so rule 4 keeps it safe.

**Simplest form.**

```baml
borrow z = Zip { first: fuel, second: spare, curr: 0 };
print(z.first);
fuel.push(1);                     // error: `fuel` is lent to `z`
```

**You want a view you can step forward.** Use `borrow mut`. You may change its `mut` fields. The frozen fields stay frozen, so looking at `fuel` is all it needs.

```baml
borrow mut z = Zip { first: fuel, second: spare, curr: 0 };
z.curr += 1;                      // ok
print(fuel);                      // ok: `z` only looks at `fuel`
z.first.push(3);                  // error: `first` is frozen
```

**You want to own the view.** **Not possible** when its parts are borrowed. An owner could keep it after they are gone.

```baml
function zip<T>(a: T[], b: T[]) -> Zip<T, T> {
  own z = Zip { first: a, second: b, curr: 0 };  // error: `a` is borrowed, not owned
  z
}
```

**You want a function to build a view for its caller.** Loan it. Write `mut` on the result, because the caller will step it.

```baml
function zip<T>(a: T[], b: T[]) -> mut Zip<T, T> loans { a, b } {
  borrow mut z = Zip { first: a, second: b, curr: 0 };
  loan z
}

borrow mut z = zip(fuel, spare);
z.curr += 1;                      // ok
```

**Why `mut` on the result.** `loans { a, b }` says the *sources* are only looked at. It can't say whether the *result* may change. Without the mark, these two have the same signature, and one of them would let a caller change something it was only shown.

```baml
function fresh(a: int[], b: int[]) -> mut Zip<int, int> loans { a, b } {
  borrow mut z = Zip { first: a, second: b, curr: 0 };
  loan z                          // ok: made here, nobody else can see it
}

function same(z: Zip<int, int>) -> mut Zip<int, int> loans { z } {
  loan z                          // error: `z` is only a look, the result says `mut`
}
```

When every place in the clause is `mut`, the result is changeable and needs no mark. Either way, a changeable result must come from a `borrow mut`. Otherwise one list could be handed out twice, as two fields that both claim they may change it.

```baml
class Boosters {
  mut left: int[]
  mut right: int[]
}

function both(mut fuel: int[]) -> Boosters loans { mut fuel } {
  borrow t = Boosters { left: fuel, right: fuel };  // ok: two looks
  loan t                          // error: `t` is only a look, the result can change
}
```

Asking for both fields as `mut` fails earlier. One value can't be lent twice in one literal, just as in one call.

```baml
class Boosters {
  mut left: int[]
  mut right: int[]
}

borrow mut t = Boosters {
  left: mut fuel,
  right: mut fuel                 // error: `fuel` is already lent to `left` for change
};
```

The clause has to be honest too. If the result can change a source, the clause says `mut` for that source.

```baml
function hook_up(mut fuel: int[]) -> mut Pump loans { fuel } {
  borrow mut pump = Pump { tank: mut fuel, at: 0 };
  loan pump                       // error: `pump` can change `fuel`, write `loans { mut fuel }`
}
```

**You want a view that changes what it covers.** Put the borrow in a `mut` field and mark it `mut`.

```baml
class Pump {
  mut tank: int[]
  mut at: int

  function step(mut self) -> void {
    self.tank.push(self.at);
    self.at += 1;
  }
}

borrow mut pump = Pump { tank: mut fuel, at: 0 };
pump.step();
drop pump;
print(fuel);                      // `fuel` was changed
```

**You want to fill a `mut` field from something you may only look at.** **Not possible** under `borrow mut`.

```baml
function hook_up(fuel: int[]) -> void {
  borrow mut pump = Pump { tank: fuel, at: 0 };  // error: `tank` can change, `fuel` is only a look
}
```

**You want to assign to a borrowed `mut` field.** It writes to the original. A borrowed field *is* the place it came from.

```baml
borrow mut pump = Pump { tank: mut fuel, at: 0 };
pump.tank = [7];
drop pump;
print(fuel);                      // [7]
```

Assigning to the view itself is different. `pump = Pump { ... }` puts a new object in `pump` and leaves `fuel` alone.

**You want to swap a value out through a `borrow mut`.** **Not possible** in general. The name might be a view, and the piece you took out would be an owned object made of borrows. Arrays offer `remove` and `swap(i, j)`, because array elements are always owned.

**You want to take a view apart.** Each piece is a borrow of that part of the view.

```baml
borrow mut z = zip(fuel, spare);
borrow Zip { first, second, mut curr } = z;
curr += 1;                        // ok
print(first, second);             // ok
```

**You want to change a frozen piece after taking it apart.** **Not possible.**

```baml
borrow mut z = zip(fuel, spare);
borrow mut first = z.first;       // error: `first` is frozen
```

**You want an array of borrows.** **Not possible.** Store indexes, or copy. This is the biggest thing Rust can do that this can't.

---

## 8. Loops

**The idea.** A loop borrows one element at a time, and the borrow ends before the next step. The word on the loop variable says what you get.

**Simplest form.**

```baml
for (borrow lamb in rocket.crew) {
  print(lamb.name);
}
```

**You want to change each element.**

```baml
for (borrow mut lamb in rocket.crew) {
  lamb.name = "Baaz";
}
```

**You want to keep each element.** This uses up the list.

```baml
for (own lamb in lambs) {
  rocket.crew.push(own lamb);
}
print(lambs);                     // error: `lambs` was given to the loop
```

**You want to walk two lists together.** Loop over a `zip`. `Zip` implements `iter`, whose `next` takes `mut self` and loans from `first` and `second`.

```baml
borrow mut z = zip(fuel, spare);
for (borrow (a, b) in z) {
  print(a, b);
}
```

Each pair is a loan from `z`, so it ends before `next` runs again. You can't keep one pair while asking for another.

**You want to add to the list you are looping over.** **Not possible.** Collect first, then add.

```baml
for (borrow x in fuel) {
  fuel.push(x);                   // error: `fuel` is lent to the loop
}
```

**You want to give a value away inside a loop.** **Not possible** if it was declared outside. The second time around it would be gone.

```baml
while (stage > 0) {
  jettison(own fuel);             // error: `fuel` is given away again on the next pass
  stage -= 1;
}
```

---

## 9. Closures: views that run

**The idea.** A closure is a view whose fields are the names it uses. Making one borrows those names. So sections 5 and 7 already say where it may go. `| |` before the body lists what it changes or takes. Anything else it uses is a look, at just the field it names. Numbers and strings are copied in.

| The closure | Its type | Who may call it |
| --- | --- | --- |
| only looks | `(int) -> void` | anyone, many at once |
| lists a `mut` | `mut (int) -> void` | one caller at a time |
| gives away something it took | `once (int) -> void` | its owner, one time |

**Simplest form.** Pass it straight in. The borrow ends with the call. A closure written in place needs no mark.

```baml
fuel.for_each((x) -> { print(rocket, x); });  // looks at `rocket`
```

**You want it to change a local.** List the local as `mut`.

```baml
fuel.for_each((x) -> |mut thrust| { thrust += x; });
print(thrust);                    // ok: the borrow ended with the call
```

**You forgot to list it.**

```baml
fuel.for_each((x) -> { thrust += x; });  // error: write `|mut thrust|`
```

**You want to name it.** It borrows, so it is a `borrow`. It locks what it uses, exactly like a view.

```baml
borrow report = () -> { print(rocket); };
report();
rocket.rename(0, "Baaz");         // error: `rocket` is lent to `report`
report();
```

**You want to name one that changes something.** That is a `borrow mut`, because calling it changes what it holds.

```baml
borrow mut boost = (x: int) -> |mut thrust| { thrust += x; };
boost(1);
print(thrust);                    // error: `thrust` is lent to `boost` for change
drop boost;
print(thrust);                    // ok
```

**You want to store it.** Then it must own everything it uses.

```baml
own report = () -> |own rocket| { print(rocket); };
report();
report();                         // ok: it only looks at what it owns
print(rocket);                    // error: `rocket` was given to `report`
```

**You want to store one that borrows.** **Not possible.** It is a view, and a view can't be owned.

```baml
own report = () -> { print(rocket); };  // error: this closure borrows `rocket`
```

**You want to return one that borrows.** Loan it, like any view.

```baml
function renamer(mut rocket: Rocket) -> mut (string) -> void loans { mut rocket } {
  borrow mut f = (name: string) -> |mut rocket| { rocket.rename(0, name); };
  loan f
}
```

**You want it to give away something it took.** Calling it uses it up, so it must be owned. A `once` closure named with `borrow` can't be called.

```baml
own eject = () -> |own fuel| { jettison(own fuel); };
eject();
eject();                          // error: `eject` was used up by the first call
```

**You want a closure that changes the list it is walking.** **Not possible.** The list is already lent to the call.

```baml
fuel.for_each((x) -> |mut fuel| { fuel.push(x); });  // error: `fuel` is lent for change in the same call
```

**You want a closure to keep its own changing state.** **Not possible.** A closure's owned fields are frozen. Use a class with a `mut` field and a `mut self` method.

---

## 10. Tasks: closures that run at the same time

**The idea.** `spawn` starts a closure alongside your code. The `scope` around it holds the closure's borrows, and waits for every task before it ends. So the rule "many looks or one change" now holds between tasks, and data races can't be written.

**Simplest form.** Many tasks may look at one thing. A future is an ordinary owned value, because the scope holds the borrows. `await` uses it up. A `spawn` needs a `scope` around it in the same function. A closure body and a task body each count as their own function.

```baml
scope {
  own a = spawn { rocket.headcount() };
  own b = spawn { rocket.headcount() };
  print(await a, await b);
}
```

```baml
scope {
  borrow go = () -> { spawn { print(rocket); }; };  // error: this closure has no `scope` of its own
}
```

**You want to change something the tasks are looking at.** **Not possible** until the scope ends. Awaiting one task doesn't free it.

```baml
scope {
  own a = spawn { rocket.headcount() };
  rocket.rename(0, "Baaz");       // error: `rocket` is lent to a task until the scope ends
}
rocket.rename(0, "Baaz");         // ok
```

**You want one task to change something.** List it as `mut`. That task is its only user until the scope ends.

```baml
scope {
  spawn |mut fuel| { fuel.push(1); };
}
print(fuel);                      // ok
```

**You want two tasks to change the same thing.** **Not possible** directly.

```baml
scope {
  spawn |mut fuel| { fuel.push(1); };
  spawn |mut fuel| { fuel.push(2); };  // error: `fuel` is lent to a task for change
}
```

A loop counts too. A task from the first pass is still running on the second.

```baml
scope {
  while (stage > 0) {
    spawn |mut fuel| { fuel.push(1); };  // error: the task from the last pass still has `fuel`
    stage -= 1;
  }
}
```

**You want two tasks to change two fields.** Fields lock separately here too.

```baml
class Base {
  mut oxygen: int[]
  mut snacks: int[]
}

own base = Base { oxygen: [], snacks: [] };
scope {
  spawn |mut base.oxygen| { base.oxygen.push(1); };
  spawn |mut base.snacks| { base.snacks.push(2); };  // ok: a different field
}
```

**You really do want two tasks to change the same thing.** Put it in a `Mutex`. Every copy of the handle reaches the same box, and locking only looks at the handle. The lock is a borrow, so it is released by `drop` or the end of the block.

```baml
own launches = Mutex.new(0);
scope {
  spawn { borrow mut count = launches.lock(); count += 1; };
  spawn { borrow mut count = launches.lock(); count += 1; };
}
```

`lock(self) -> mut T loans { self }` has the same shape as `zip`: a look goes in, something changeable comes out. For a value that already exists, only the built-in `Mutex` may do that, because it checks at run time.

**You want to hold on to a piece of what's inside.** Name the lock first. The name is what keeps it locked.

```baml
own airlock = Mutex.new(Rocket { crew: [lamb], name: "Baa-pollo 11" });
borrow mut c = airlock.lock().crew[0];  // error: name the lock first
borrow mut inside = airlock.lock();
borrow mut d = inside.crew[0];    // ok: `inside` can't end before `d`
```

**You want a function to loan out something it locked.** It works like any other cleanup. The lock opens when the caller is done.

```baml
function board(airlock: Mutex<Rocket>) -> mut Lamb[] loans { airlock } {
  borrow mut inside = airlock.lock();
  loan inside.crew
}

own airlock = Mutex.new(Rocket { crew: [lamb], name: "Baa-pollo 11" });
borrow mut crew = board(airlock);
crew[0].name = "Woolly";
drop crew;                        // the lock opens here
```

The clause says `airlock`, but not that it is locked. Locking it again while you hold `crew` waits forever, or panics on the same task.

**You want to give a task its own data.** List it as `own`.

```baml
scope {
  spawn |own fuel| { jettison(own fuel); };
  print(fuel);                    // error: `fuel` was given to the task
}
```

**You want a task to use something made inside the scope.** Give it away. A task can't borrow it, because it ends before the scope finishes waiting. The same goes for a borrowed loop variable.

```baml
scope {
  own part = [1, 2];
  spawn { print(part); };         // error: `part` ends before the task might
}
```

**You want one task per element.** Take each element, and give it to its task.

```baml
scope {
  for (own lamb in lambs) {
    spawn |own lamb| { print(lamb); };
  }
}
```

**You want a task that outlives the scope.** It can't borrow anything, so every capture is `own`. Talk to it through a channel. Sending gives the value away.

```baml
own radio = Channel.new();
own tx = radio.sender();
spawn detached |own fuel, own tx| { tx.send(own fuel); };
own reply = await radio.receive();
```

**You want a detached task to borrow.** **Not possible.** Nothing would keep the source alive.

```baml
spawn detached { print(rocket); };  // error: a detached task can't borrow `rocket`
```

**You want the compiler to catch deadlocks.** **Not possible.** Locking a box you already hold panics. A cycle of locks between tasks hangs.

**What happens on failure.** Leaving a scope by an error cancels its tasks, then waits for them. Only then do the borrows end. An error inside a lock releases it.

---

## 11. Types, unions and the host

**You want `unknown` or a type parameter to hold anything.** It can. Ownership is on the binding, so a `T` is never secretly a borrow.

**You want to pass a loaning function as a value.** Its type keeps the clause, as in `(mut r: Rocket, int) -> Lamb loans { mut r.crew }`. A type without the clause doesn't accept it.

**You want to pass an `int[]` where a function takes `mut fuel: (int | string)[]`.** **Not possible.** It could push a string into your list. A `mut` borrow needs the exact type. A look or an `own` accepts a narrower one. `Mutex` and channel types always need the exact type, since even a look at one can put something in. So does any class with one inside.

**You want to check a field and then use it.** `rocket.kind is A && rocket.kind.x` can narrow safely. Nobody else can change `rocket` between the two.

**You want to call a function from the host language.** The host can't be held to these rules. An exported function takes bare or `own` parameters and returns owned values. It has no `mut` parameters and no `loans`. A bare parameter crosses as a copy, or as a handle that dies when the call returns.

---

## Every compiler error in one place

| You tried to | Instead |
| --- | --- |
| use a value after giving it away | borrow it, or `.copy()` |
| pass to an `own` parameter without `own` | write `own` at the call |
| give away something you only borrowed | ask for `own` in the signature |
| change something through a look | ask for `mut` |
| change a field not marked `mut` | mark it, or replace the object |
| look at something lent for change | `drop` the borrow first |
| change, give away or drop something lent | `drop` the borrow first |
| lend one value twice in a call, once for change | copy one, or split the call |
| take a field or element out by naming it | `remove`, or copy |
| own an object made of borrows | build it under `borrow` |
| fill a `mut` field from a look, under `borrow mut` | pass it as `mut` |
| store a borrow in a field or array | store an index, or copy |
| return a borrow | use `loan` |
| loan something not in the `loans` clause | add it to the clause |
| touch something in a `defer` that the clause doesn't list | add it to the clause |
| `loan` while holding another loan | `drop` it first, or list what it holds |
| keep something that was loaned to you | `.copy()`, or have the function return it |
| loan a changeable result from a look | borrow it as `mut` |
| change a source the clause only looks at | write `mut` in the clause |
| keep a piece of a locked value without naming the lock | name the lock |
| `spawn` with no `scope` in the function | add one, or `spawn detached` |
| let a borrow leave its source's block | declare the source further out |
| add to a list while looping over it | collect, then add |
| give away an outer value inside a loop | move it out of the loop |
| own a closure that borrows | name it with `borrow`, or capture with `own` |
| change a name a closure doesn't list | list it as `\|mut x\|` |
| touch what a task is using | wait for the scope to end |
| change one thing from two tasks | use a `Mutex` |
| borrow a scope's local in a task | give it with `own` |
| detach a task that borrows | give it `own` values |

## Where this differs from the walkthrough code

The walkthrough was live. Making it hold together took these changes. Its `Foo` is `Rocket` here, and its `Car` is `Lamb`.

| Walkthrough | Here | Why |
| --- | --- | --- |
| "`z` must outlive `a` and `b`" | `a` and `b` must outlive `z` | Said the other way round, `z` could be used after `a` is gone. |
| `-> Zip<T, T> loans { a, b }` used with `borrow mut z` | `-> mut Zip<T, T> loans { a, b }` | The old signature also fits a function that loans an existing look, which could then be changed. |
| `items: Car[]`, changed by `register` | `mut items: Car[]` | Fields became frozen by default later in the same session. |
| a borrowed `mut` field, meaning unstated | it is the original place, not a pointer to the value | Otherwise swapping it out through a view gives one value two owners. |
| `names: string`, read as `foo.name` | `name: string` | Typo. The constructor also left it out. |
| `curr: 0` as a field type | `curr: int` | `0` would allow only the value 0. |

## How this was checked

The rules hold up in a model of the language. There is no compiler support yet, so none of this has run on real BAML.

| Check | Result |
| --- | --- |
| Every snippet here, through a checker written from the rules | 92 snippets. All 54 error lines are rejected, and nothing else is. |
| Every program of up to 4 statements, built from 64 kinds of statement | 1,542,016 tried and 397,500 accepted. None went wrong when run. |
| Random larger programs | 70,916 accepted, about 754,000 statements. None went wrong when run. |
| Each rule switched off in turn | For 20 of 21 rules, some accepted program then goes wrong. The other is writing `mut` and `own` at a call, which is there for the reader. |
| Every snippet rewritten in Rust | All 92 compile once the error lines are taken out or fixed. Rust rejects 47 of the 54 error lines for the same reason. In 4 this design is stricter, and 3 have no Rust equivalent. A `defer` after a loan becomes a guard type with a `Drop`. |
| `loan` with `defer` and cleanup, 33 programs with a known answer | All accepted or rejected as expected. Where cleanup prints something, it prints in the right order. |
| A machine-checked proof of the core, in Lean | An accepted program never uses a dead value, gives a value two owners, changes something another name is looking at, or has a data race. |

"Went wrong" means a separate interpreter saw one of those four things happen in memory.

The checks also changed the design. They found that a function could turn a look into a change, that a lock could be let go while something still pointed inside, that a `Mutex` could be filled through a wider type, that a closure could start a task nobody waited for, that a `loans` clause could promise only a look and hand back a change, and that a loop variable could be loaned without being in the clause. Each is now an error above.

**What the proof leaves out:** cleanup that runs after a loan, types, function bodies (it trusts each `loans` clause), `Mutex`, detached tasks, `await`, `once` closures, and thrown errors. The checker and random programs cover cleanup, `Mutex`, tasks and function bodies. Channels, `catch`, wider types and everything in section 11 were only checked by hand, partly against Rust.

Everything is in `verification/`, next to this file in the repo.

## Open decisions

1. **Keywords.** `own x` could become `let x`, and `borrow x` could become `let ref x`. Nothing in the rules depends on it: an owner can always change its value, so a plain `let` loses no information.
2. **Dropping `own` and keeping only `mut`.** This works for variables, not for parameters. `mut rocket` gives `rocket` back and `own rocket` doesn't, and the caller has to know which.
3. **`own` inside literals.** `Rocket { crew: [lamb] }` takes `lamb` without a mark, while a call needs one. Requiring `[own lamb]` would be consistent, and noisier.
4. **Inferring `loans`.** Possible for private functions. Public signatures should keep it, or a body edit could break callers.
5. **Borrowed `mut` fields.** They need a pointer to a slot at run time, and so does `borrow mut curr` on an `int`. The cheaper option is to ban borrowed `mut` fields, which loses views like `Pump`.
6. **Ending borrows early.** Here a borrow lasts to `drop` or the end of the block. Ending it after its last use would accept more programs and make `drop` rare.
7. **Host handles.** Copy a bare parameter, or pass a handle that expires.
8. **A `defer` that throws after a loan.** The error would surface in the caller, on the line where the borrow ends. Either allow that, or require such a `defer` to handle its own errors.
9. **Showing that a loan has cleanup.** The signature lists what is locked, but not that code runs when the borrow ends. A `defer` can be slow, so callers may want to see it.
