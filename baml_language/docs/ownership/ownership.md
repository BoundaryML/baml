# Ownership in BAML

## 1. What it is

Every value has **one owner**. Everyone else **borrows** it, for a stretch of code you can see. The compiler checks both, so a value can't be used after it's gone, and nobody can change it while someone else is looking. When the owner ends, the value is cleaned up.

Closures, tasks, background work and globals all follow from that one idea. There is no lifetime syntax.

This is a design, not a shipped feature. Today's compiler and runtime don't do this yet, and we expect to change both.

## 2. Overview

### 2.1 What this doc introduces

- **Owning and borrowing** ([section 3](#3-owning-and-borrowing)). `own` keeps a value, `borrow` looks at it, `borrow mut` changes it. This covers objects made of borrows, taking things apart, `Clone`, `defer` and `drop`.
- **Loans** ([section 4](#4-loans)). A function can hand its caller a borrow with `lend`. Its signature says what stays locked, with `lends { ... }`.
- **`binding_lifetime`** ([section 5](#5-testing-it-with-binding_lifetime)). Ask the compiler what you may do with a name, and assert it in a test.
- **Closures** ([section 6](#6-closures)). A closure borrows or owns what it uses. Its type says who may call it.
- **Structured concurrency** ([section 7](#7-structured-concurrency)). `spawn` starts a task, and a `scope` waits for it. So a task may borrow.
- **Process-level concurrency** ([section 8](#8-process-level-concurrency)). `global_spawn` starts a task that outlives your function. So it must own what it uses.
- **Global variables** ([section 9](#9-global-variables)). A `global` lives as long as the program, and everyone may look at it.
- **What needs all of that** ([section 10](#10-what-needs-all-of-the-above)). Unions, generics, functions known only while running, reflection, and the host language.
- **Reference** ([section 11](#11-reference)). Every error, everything that isn't possible, what the runtime has to do, what is decided, and what is still open.

### 2.2 What you may know already

| From | The same here |
| --- | --- |
| Rust | One owner. Giving a value away ends the old name. Many looks or one change. `Clone` is asked for. Cleanup runs when the owner ends. The three kinds of closure are Rust's `Fn`, `FnMut` and `FnOnce`. |
| Swift | `defer` runs at the end of the block. In Go it waits for the end of the function. |
| Python | A function that lends and then cleans up works like a `@contextmanager`: it stops in the middle while the caller works, and finishes after. |
| Trio | A `scope` is a nursery: it doesn't end until every task in it has. |
| Go | Channels. But here, sending gives the value away. |

### 2.3 What differs from Rust, and why

- **Ownership is on the name, not in the type.** There is one type, `Item`. Whether you own it or borrow it is the word in front of the name. So a generic `T` is never secretly a borrow.
- **No lifetimes in types.** The compiler follows where each borrow came from, and a signature says it with `lends { ... }`. The price: something you own can't hold a borrow, and you can't collect borrows in a list as you go ([section 3.8](#38-objects-and-lists-made-of-borrows)).
- **A borrow lasts to `drop` or the end of the block,** not to its last use. You can always see where it ends. That matters because cleanup may run there, such as opening a lock.
- **A function can lend something it made.** Its values and its `defer` blocks wait until the caller is done ([section 4.3](#43-lending-something-you-made)).
- **Class fields are frozen unless marked `mut`,** for the owner too ([section 3.7](#37-what-a-class-says-about-itself)).
- **A dead name stays dead.** You can't fill it again ([section 3.1](#31-one-owner)).
- **A class with a `drop` can't hold borrows** ([section 3.15](#315-a-class-with-a-drop)).

### 2.4 The new syntax

The examples write `Clone` and `Mutex`. Real code writes `baml.Clone` and `baml.Mutex`, because the library's names are under `baml`. A function type in a field or after a name also says what it throws there: `() -> int throws never`.

| You write | It means | More |
| --- | --- | --- |
| `own x = ...` | `x` is the owner. It can read, change, and give the value away. Nobody else has it. | [3.1](#31-one-owner) |
| `borrow x = ...` | `x` can look at someone else's value. Others may look too, but not change it. | [3.2](#32-looking-borrow) |
| `borrow mut x = ...` | `x` can look at it and change it. Others may not touch it. | [3.3](#33-changing-borrow-mut) |
| `drop x` | `x` is finished, here. If it was a borrow, others get their access back. | [3.4](#34-finishing-early-drop-x) |
| `mut x: T`, `own x: T` | parameters that change or keep what you pass. A bare one looks. | [3.5](#35-passing-to-a-function) |
| `mut self`, `own self` | the same, for a method's object | [3.5](#35-passing-to-a-function) |
| `mut name: T` in a class | this field can change after construction | [3.7](#37-what-a-class-says-about-itself) |
| `own Cart { items } = cart` | take an object apart. `borrow` looks at the parts instead | [3.9](#39-taking-things-apart) |
| `[first, ..rest]` in a pattern | the same for a list | [3.9](#39-taking-things-apart) |
| `...x` in a literal | every piece of `x`, written out | [3.9](#39-taking-things-apart) |
| `take_all()` | everything out of a list, a map or bytes, leaving it empty | [3.10](#310-emptying-a-list-a-map-or-bytes) |
| `implements Clone {}` | this class can be cloned. The compiler writes how | [3.13](#313-clone) |
| `defer { ... }` | run this at the end of the block, whatever happens | [3.14](#314-cleaning-up-with-defer) |
| `implements baml.Drop` | run this class's `drop(last self)` when the object ends | [3.15](#315-a-class-with-a-drop) |
| `lend x` | end this function, and hand a borrow to my caller | [4.1](#41-lending-a-piece-of-an-argument) |
| `lends { ... }`, `lends mut { ... }` | what stays locked while the caller has it | [4.1](#41-lending-a-piece-of-an-argument) |
| `binding_lifetime x` | what may be done with `x` on this line | [5](#5-testing-it-with-binding_lifetime) |
| `() -> \|mut x, own y\| { ... }` | a closure that changes `x` and keeps `y` | [6](#6-closures) |
| `mut (int) -> void`, `once (int) -> void` | the type of a closure that changes something, or works one time | [6](#6-closures) |
| `scope { ... }` | wait here for every task started inside | [7](#7-structured-concurrency) |
| `spawn { ... }`, `await x` | start a task in this scope, and wait for its result | [7.2](#72-working-with-tasks) |
| `global_spawn { ... }` | start a task in the background | [8](#8-process-level-concurrency) |
| `global X = ...` | lives as long as the program, and is only looked at | [9](#9-global-variables) |
| `AnyFunction` | any function at all. `match` it as a `SharedFunction`, `MutFunction` or `OnceFunction` to call it | [10.2](#102-functions-you-only-know-while-running) |

**You want to know where a word goes.**

| Word | Its place |
| --- | --- |
| `\|mut x, own y\|` | right before the body's `{`, after the result type, `lends` and `throws`: `(n: int) -> int \|mut total\| { ... }`, `spawn \|own x\| { ... }` |
| `lends { ... }` | after the result type and before `throws`. A closure can have one too |
| `mut` in a pattern | before one name, only under a `borrow`: `borrow [mut first, .., last] = ...` |
| `own x`, `mut x` | before an argument, or before a value in an object, a list or a map. Nowhere else |
| `last` | only before `self`, in the `drop` of `baml.Drop` |
| `drop`, `lend`, `binding_lifetime` | on the same line as what follows. `drop` takes one name, not a part like `x.y` |

In a function type, a `mut` before a function without a name is part of that function's own type. Name the parameter, or add parentheses, to mark the parameter instead:

```text
type A = (mut (int) -> void) -> void        // looks at a function that changes something
type B = (mut step: (int) -> void) -> void  // may put another function in `step`
type C = (mut ((int) -> void)) -> void      // the same as B
```

`if (own [x] = xs) { ... }` works with and without the parentheses, and so does `while`.

None of these words is reserved. A variable, field, function or class can still be called `own`, `drop` or `lend`.

### 2.5 Six rules

Everything below follows from these.

1. **One owner.** A value sits in one place: a variable, a field, or a slot in a list or a map.
2. **Many looks or one change.** While something is borrowed, either everyone may look or exactly one name may change it.
3. **A borrow can't be kept.** It can't go into an owned value, a list you can change, or an owned return.
4. **A borrow never outlives what it borrows from.** The compiler tracks this as the borrow's **sources**.
5. **Signatures tell the truth.** `mut`, `own` and `lends { ... }` are everything a caller needs to know.
6. **Fields are frozen unless marked `mut`.** This holds all the way down.

### 2.6 The classes in the examples

The examples come from an online store. They share these two classes. `prices` and `sale` are lists of prices, `item` is an item, `new_items` is a list of them, and `cart` is a cart. `archive` is a function that keeps the list you give it. The last method below lends, which is [section 4](#4-loans).

```baml
class Item {
  mut name: string
}

class Cart {
  mut items: Item[]
  customer: string

  function new(own item: Item) -> Cart {
    Cart { items: [item], customer: "Ada" }
  }

  function count(self) -> int {
    self.items.length()
  }

  function rename(mut self, index: int, name: string) -> void {
    self.items[index].name = name;
  }

  function item(mut self, index: int) -> Item lends mut { mut self.items } {
    lend self.items[index]
  }
}
```

---

## 3. Owning and borrowing

### 3.1 One owner

**The idea.** The block that declares a value owns it. The owner can always change it. When the owner goes away, so does the value. You own the *binding*: ownership is never part of a type.

**Simplest form.**

```baml
own prices = [1, 2, 3];
prices.push(4);                   // the owner can change it
```

**You want a second name for it.** Giving it to another owner ends the first name.

```baml
own sale = prices;
print(prices);                    // error: `prices` was given to `sale`
```

**You want to keep both.** Make a second value. A list can be cloned when everything in it can ([section 3.13](#313-clone)).

```baml
own sale = prices.clone();
prices.push(1);                   // ok: two separate lists
```

**You want numbers and strings to just work.** They do. Only things that can't change are copied silently: numbers, strings, `bool`, `null` and enums. Everything else is given away. That covers lists, maps and `uint8array`, a class that holds only numbers, and a `Mutex` or a channel. In a generic function a `T` is given away too, because it could be a list.

```baml
own quantity = 5;
own next = quantity;
print(quantity);                  // ok
```

**You want to put a value inside another one.** The literal takes it.

```baml
own cart = Cart { items: [item], customer: "Ada" };
print(item);                      // error: `item` was given to `cart`
```

**You want to give a value away on only some paths.** After the paths meet, the name is dead. Only running the program tells whether the `if` was taken. If it was, `sale` owned the list and discarded it at the closing `}`.

```baml
if (quantity > 3) {
  own sale = prices;
}
print(prices);                    // error: `prices` may have been given away
```

**You only wanted a second name inside the `if`.** Borrow it. The borrow ends at the `}`, so `prices` is whole again.

```baml
if (quantity > 3) {
  borrow sale = prices;
  print(sale);
}
print(prices);                    // ok
```

**You want to use a name again after giving its value away.** A dead name stays dead, so you can't fill it again. Declare a new one. It may have the same name.

```baml
own sale = prices;
prices = [9];                     // error: `prices` was given to `sale`
own prices = [9];                 // ok: a new `prices`, which hides the old one
```

**You want two owners of one value.** **Not possible.** Nobody could say when the value ends. Borrow it ([section 3.2](#32-looking-borrow)), clone it ([section 3.13](#313-clone)), or share it in a `Mutex` ([section 7.3](#73-sharing-with-a-mutex)).

### 3.2 Looking: `borrow`

**The idea.** `borrow` gives a name to something you don't own. It lasts until the end of the block, or until you `drop` it ([section 3.4](#34-finishing-early-drop-x)). While it's open, nobody can change what it points at.

**Simplest form.**

```baml
borrow items = cart.items;
print(items.length());
```

**You want to look from several places.** Looks stack.

```baml
borrow a = cart.items;
borrow b = cart.items;
print(a, b, cart.items);          // ok: everyone is only looking
```

**You want to borrow something brand new.** That's fine. Nobody else owns it, so it stays until the name ends.

```baml
borrow extras = [1, 2, 3];
print(extras);
```

**You want to take the value out through a borrow.** **Not possible.** It would leave a hole, or a second owner. Remove it, or clone it. For a field, `take_all` empties a list ([section 3.10](#310-emptying-a-list-a-map-or-bytes)), or you can take the whole object apart ([section 3.9](#39-taking-things-apart)).

```baml
own item = cart.items[0];         // error: `cart.items` still owns it
own gone = cart.items.remove_at(0);  // ok: the list gives it up
```

**You want to give away something while it is borrowed.** **Not possible.** The new owner could end it, or change it, while the borrow still looks at it.

```baml
borrow items = cart.items;
own other = cart;                 // error: `cart.items` is lent to `items`
```

### 3.3 Changing: `borrow mut`

**The idea.** `borrow mut` can change what it points at. While it is open, nobody else can even look, because they would see it change halfway.

**Simplest form.**

```baml
borrow mut item = cart.items[0];
item.name = "Lamp";
print(cart.items);                // error: `cart.items` is lent to `item` for change
print(item);
```

**You want to use the rest of the object meanwhile.** Class fields lock separately.

```baml
borrow mut item = cart.items[0];
print(cart.customer);             // ok: a different field
print(item);
```

**You want to call a method on the object meanwhile.** A method borrows the whole object, so it waits.

```baml
borrow mut item = cart.items[0];
print(cart.count());              // error: `count` looks at all of `cart`
print(item);
```

**You want two elements of one list for change.** **Not possible** by index. The compiler can't tell `i` from `j`, so it treats a list as one thing. Use a list pattern ([section 3.9](#39-taking-things-apart)), or a method that proves they differ, such as `prices.swap(i, j)`.

```baml
borrow mut a = cart.items[0];
borrow mut b = cart.items[1];     // error: `cart.items` is lent to `a` for change
```

### 3.4 Finishing early: `drop x`

**The idea.** `drop x` means "`x` is finished", here instead of at the end of the block. What happens depends on what `x` was.

| `x` was | `drop x` ends |
| --- | --- |
| an `own` | the value. If its class has a `drop`, that runs now ([section 3.15](#315-a-class-with-a-drop)) |
| a `borrow` | only the borrow. The value stays, and its owner gets its access back |

**Simplest form.**

```baml
own list = [1, 2];
drop list;
print(list);                      // error: `list` was dropped
```

**You want access back sooner.** `drop` the borrow.

```baml
borrow mut item = cart.items[0];
drop item;
print(cart.items);                // ok
```

**You want to drop something that is lent.** **Not possible.** The borrow would point at nothing. End the borrow first.

This holds for a borrow of a borrow too. If a borrow is dropped on only one path, its name is dead after the paths meet, and the lock stays until the block ends.

```baml
borrow x = cart.items;
borrow y = x;
drop x;                           // error: `x` is lent to `y`
print(y);
```

### 3.5 Passing to a function

**The idea.** A parameter says what the function will do to your value: look at it, change it, or keep it.

| Parameter | The function may | Afterwards you |
| --- | --- | --- |
| `cart: Cart` | look | still have it |
| `mut cart: Cart` | change it | still have it, changed |
| `own cart: Cart` | do anything, including keep it | don't have it |

**Simplest form.** A bare parameter is a look.

```baml
function count_items(cart: Cart) -> int {
  cart.count()
}

own how_many = count_items(cart);
cart.rename(0, "Lamp");           // ok: `cart` is still yours
```

**You want the function to keep the value.** Write `own` in the signature and at the call, so both sides show it.

```baml
own item = Item { name: "Mug" };
own cart = Cart.new(own item);
print(item);                      // error: `item` was given to `Cart.new`
```

**You forgot `own` in the signature.** Then you only have a look, and a look can't be put inside a new value.

```baml
function new_cart(item: Item) -> Cart {
  Cart { items: [item], customer: "Ada" }  // error: `item` is borrowed, not owned
}
```

**You forgot `own` at the call.**

```baml
own cart = Cart.new(item);        // error: `Cart.new` keeps `item`, write `own item`
```

**You want the function to change your value.** Write `mut` in both places.

```baml
function add_freebie(mut prices: int[]) -> void {
  prices.push(0);
}

add_freebie(mut prices);
print(prices);                    // ok
```

**You want to call a method that changes the object.** The method says `mut self`. The receiver needs no mark, but you must be allowed to change it.

```baml
cart.rename(0, "Lamp");           // ok: you own `cart`
```

**You want a method to use up its object.** Take `own self`. The call has no mark, the same as for `mut self`.

```baml
class Order {
  mut lines: int[]

  function add(own self, price: int) -> Order {
    self.lines.push(price);
    self
  }
}

own order = Order { lines: [] }.add(5).add(7);
own bigger = order.add(9);
print(order);                     // error: `order` was given to `add`
```

**You want to change something you were only lent.** **Not possible.** The caller was promised that you only look. Ask for `mut` in the signature.

```baml
function preview(cart: Cart) -> void {
  cart.rename(0, "Poster");       // error: `rename` needs `mut cart`
}
```

**You want to pass one value twice, once for change.** **Not possible.** The function would see one change while it makes the other. Clone one of them, or split the call.

```baml
function add_count(mut to: int[], from: int[]) -> void {
  to.push(from.length());
}

add_count(mut prices, prices);    // error: `prices` is lent for change in the same call
```

Arguments are worked out before anything is lent, and the receiver is looked up last. So this is fine.

```baml
prices.push(prices.length());     // ok
```

### 3.6 How long things live

**The idea.** Two sentences replace lifetimes.

- **What an object owns lives exactly as long as the object.**
- **What an object borrows must outlive the object.**

So an object may never outlive something it borrowed. Every borrow has **sources**: the places it came from. A source can't be changed, given away, or dropped until the borrow is gone. Sources add up through every step.

**Simplest form.**

```baml
borrow items = cart.items;        // source of `items`: `cart.items`
borrow first = items[0];          // sources of `first`: `items`, and so `cart.items`
cart.items.push(own item);        // error: `cart.items` is lent to `items`
print(first);
```

**You want a borrow to leave the block its source lives in.** **Not possible.** The source ends at the `}`, and nothing in a block can wait for the borrow. Declare the source outside the block. A function can make its values wait ([section 4.3](#43-lending-something-you-made)), but a block can't.

```baml
borrow x = {
  own t = [1, 2];
  borrow y = t;
  y                               // error: `t` ends here
};
```

**You want to take a part out of something new.** **Not possible** past the end of its name. When only a borrow keeps a value alive, the value ends with that name, and its `drop` runs then. The whole value may leave, since the outer name then keeps it.

```baml
borrow items = {
  borrow basket = Cart.new(own item);
  basket.items                    // error: `basket` ends here, and nothing else owns its items
};
```

**You want to replace a whole object while part of it is borrowed.** **Not possible.** Replacing it changes every part.

```baml
borrow items = cart.items;
cart = Cart { items: [], customer: "Grace" };  // error: `cart.items` is lent to `items`
```

**You want to point an existing borrow at something else.** **Not possible.** Sources are fixed when the borrow is made. That is what lets the compiler do without lifetime names. Make a new borrow instead.

Assigning to a `borrow mut` changes the thing it points at. So `node = node.next` doesn't step along a list. It would put the second node where the first one was.

```baml
borrow mut r = prices;
r = [9];                          // changes `prices` itself
drop r;
print(prices);                    // [9]
```

**You want the compiler to end a borrow after its last use.** It doesn't. Every borrow lasts until `drop` or the end of the block, so you can always see where it ends.

**You want to throw an error that holds a borrow.** **Not possible.** A thrown value leaves every block, so it must be owned. If a value may have been given away before the throw, it is dead in the `catch`.

### 3.7 What a class says about itself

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

**You want to replace a frozen field.** **Not possible.** Someone may have relied on it staying the same. Replace the whole object.

```baml
cart.customer = "Grace";          // error: `customer` is frozen
```

**You want to know what to make public.** Only `mut` fields need care. A frozen field can't be broken from outside.

### 3.8 Objects and lists made of borrows

**The idea.** An object normally owns its fields. An object built under `borrow` may borrow them instead. That is a **view**. Nobody owns a view. It borrows from everything put into it, so rule 4 keeps it safe. Lists follow the same rule.

**Simplest form.**

```baml
borrow z = Zip { first: prices, second: sale, curr: 0 };
print(z.first);
prices.push(1);                   // error: `prices` is lent to `z`
```

**You want a view you can step forward.** Use `borrow mut`. You may change its `mut` fields. The frozen fields stay frozen, so looking at `prices` is all it needs.

```baml
borrow mut z = Zip { first: prices, second: sale, curr: 0 };
z.curr += 1;                      // ok
print(prices);                    // ok: `z` only looks at `prices`
z.first.push(3);                  // error: `first` is frozen
```

**You want a view that changes what it covers.** Put the borrow in a `mut` field and mark it `mut`.

```baml
class Writer {
  mut list: int[]
  mut at: int

  function step(mut self) -> void {
    self.list.push(self.at);
    self.at += 1;
  }
}

borrow mut writer = Writer { list: mut prices, at: 0 };
writer.step();
drop writer;
print(prices);                    // `prices` was changed
```

**You want to fill a `mut` field from something you may only look at.** **Not possible** under `borrow mut`. The view could then change it.

```baml
function open_writer(prices: int[]) -> void {
  borrow mut writer = Writer { list: prices, at: 0 };  // error: `list` can change, `prices` is only a look
}
```

**You want to assign to a borrowed `mut` field.** It writes to the original. A borrowed field *is* the place it came from.

```baml
borrow mut writer = Writer { list: mut prices, at: 0 };
writer.list = [7];
drop writer;
print(prices);                    // [7]
```

Assigning to the view itself is different. `writer = Writer { ... }` puts a new object in `writer` and leaves `prices` alone.

**You want two fields to change the same thing.** **Not possible.** One value can't be lent twice in one literal, just as in one call.

```baml
class Halves {
  mut left: int[]
  mut right: int[]
}

borrow mut t = Halves {
  left: mut prices,
  right: mut prices               // error: `prices` is already lent to `left` for change
};
```

**You want to own the view.** **Not possible** when its parts are borrowed. An owner could keep it after they are gone.

```baml
function zip<T>(a: T[], b: T[]) -> Zip<T, T> {
  own z = Zip { first: a, second: b, curr: 0 };  // error: `a` is borrowed, not owned
  z
}
```

**You want to build a list from things you already have.** The word on the left decides. Under `borrow`, the list borrows each thing you name. Under `own`, it takes them. Numbers and strings are copied either way.

```baml
borrow items = [item];
print(item);                      // ok: `items` only borrowed it
drop items;
own box = [item];
print(item);                      // error: `item` was given to `box`
```

**You want a borrowed list to take one of them.** Write `own` on it.

```baml
borrow lists = [own prices, sale];
print(sale);                      // ok: only borrowed
print(prices);                    // error: `prices` was given to the list
```

**You want to own a list of borrowed things.** **Not possible.** The list could outlive them.

```baml
borrow look = item;
own box = [look];                 // error: `look` is borrowed, not owned
```

**You want a list of borrows.** Build it in one go, under a plain `borrow`. Everything in it stays lent until the list ends.

```baml
borrow lists = [prices, sale];
print(lists[0], prices);          // ok: only looks
prices.push(1);                   // error: `prices` is lent to `lists`
print(lists);
```

**You want to add borrows to a list as you go.** **Not possible.** The list would have to change, and `remove` could then hand out something the list only borrowed. A list you can change owns everything in it. Store indexes, or clone. This is the biggest thing Rust can do that this can't.

```baml
borrow mut lists = [prices];      // error: a list that can change owns its elements, clone `prices`
```

### 3.9 Taking things apart

**The idea.** A pattern names the pieces of an object or a list. With `borrow` you get a borrow of each piece. With `own` the whole thing is used up, and each piece you name gets its own owner.

**Simplest form.** The pieces you don't name end there.

```baml
own Cart { items } = cart;
items.push(own item);             // ok
print(cart);                      // error: `cart` was taken apart
```

A class with a `drop` can't be taken apart, because its `drop` needs all of it. Borrow its parts instead ([section 3.15](#315-a-class-with-a-drop)).

**You want to take a view apart.** Each piece is a borrow of that part of the view. The view needs a name first, as in [section 4.3](#43-lending-something-you-made). In a `match` or an `if` it doesn't, because those hold on to it until they end.

```baml
borrow mut z = Zip { first: prices, second: sale, curr: 0 };
borrow Zip<int, int> { first, second, mut curr } = z;
curr += 1;                        // ok
print(first, second);             // ok
```

**You want to change a frozen piece after taking it apart.** **Not possible.** A piece of a frozen field is as frozen as the field.

```baml
borrow mut z = Zip { first: prices, second: sale, curr: 0 };
borrow mut first = z.first;       // error: `first` is frozen
```

**You want to take a list apart.** The same rule. The list is used up if the pattern fits, and each piece gets an owner.

```baml
match (new_items) {
  own [first, ..rest] => {
    cart.items.push(own first);
    print(rest);                  // ok: `rest` is a list you own
  },
  _ => { print(new_items); }      // ok: it didn't fit, so nothing was taken
}
print(new_items);                 // error: `new_items` was taken apart in the first arm
```

**You want to change several elements at once.** Name them in one list pattern. Two places in a pattern are never the same element, so each name gets its own borrow. The list is locked until all of them end.

```baml
if (borrow [mut first, .., mut last] = cart.items) {
  first.name = "Lamp";
  last.name = "Mug";              // ok: both at the same time
  cart.items.push(own item);      // error: `cart.items` is lent to `first`
}
```

This works for any fixed number of names, and each can go to its own task ([section 7](#7-structured-concurrency)).

**You want to borrow part of a list.** **Not possible.** You can borrow the whole list or single elements. A part, like the rest after the first, would be a list of its own, and nobody owns that list. `..` skips the ones in between. To keep them, take the list apart with `own`. A type for a borrowed part could be added later.

```baml
if (borrow [first, ..rest] = cart.items) { }  // error: a borrow can't name part of a list, write `..`
```

**You don't want a value.** `_` names nothing. A new value ends with the line, and something that has a name stays where it is. To end that, write `drop prices;`.

```baml
own _ = make();                   // the new list ends here
own _ = prices;
print(prices);                    // ok: nothing was taken
```

**You want to spread.** `...x` means the same as writing out every piece of `x`. Pieces that copy silently are copied. Otherwise `own` uses up `x`, and `borrow` borrows the pieces.

```baml
own more = [0, ...prices];
prices.push(1);                   // ok: numbers were copied
borrow both = [...cart.items, item];
print(both, cart);                // ok: only looks
own all = [...new_items];
print(new_items);                 // error: `new_items` was given to the list
```

For an object, only the fields you don't replace count. `Cart { ...cart, items: [] }` copies a string and leaves `cart` whole. `Cart { ...cart, customer: "Bo" }` needs the items, so it uses up `cart`. That is taking it apart, so it can't be a class with a `drop`.

### 3.10 Emptying a list, a map or bytes

**The idea.** A list, a map or a `uint8array` that you can change owns everything in it. So it can safely hand its contents over, and stay behind empty.

**You want to swap out a list, a map or bytes.** `take_all` hands you the contents and leaves it empty. It is a swap with a new, empty one. Today a `uint8array` has a fixed length, because two tasks may read it while a third writes. With one owner that can't happen, so its length can change.

| | One thing out | Everything out |
| --- | --- | --- |
| `T[]` | `remove`, `pop` | `take_all` |
| `map<K, V>` | `delete` | `take_all` |
| `uint8array` | an index, since a byte copies | `take_all` |

```baml
own old = cart.items.take_all();  // ok: `cart.items` is now `[]`
own part = cart.items;            // error: `cart` still owns it
```

**You want to swap a value out through a `borrow mut`.** **Not possible** in general. You can't write this function, and the library doesn't have it either.

```baml
function replace<T>(mut place: T, own new: T) -> T {
  own old = place;                // error: `place` is borrowed, not owned
  place = new;
  old
}
```

It looks harmless, since `place` is never left empty. Here is what it would do to a view:

```text
borrow mut writer = Writer { list: mut prices, at: 0 };
own old = replace(mut writer, Writer { list: [], at: 0 });
drop writer;
archive(own prices);
print(old.list);                  // reads a list that is gone
```

`old` is an owned object, but its `list` *is* `prices`. That list now has two owners, with a single task and nothing unusual in the code. `replace` can't guard against it, because all it sees is a `T`. Rust allows this swap because its types say which objects hold borrows. Ours don't, and this is part of the price.

### 3.11 Loops

**The idea.** A loop borrows one element at a time, and the borrow ends before the next step. The word on the loop variable says what you get.

**Simplest form.**

```baml
for (borrow item in cart.items) {
  print(item.name);
}
```

**You want to change each element.**

```baml
for (borrow mut item in cart.items) {
  item.name = "Lamp";
}
```

**You want to keep each element.** This uses up the list.

```baml
for (own item in new_items) {
  cart.items.push(own item);
}
print(new_items);                 // error: `new_items` was given to the loop
```

**You want to add to the list you are looping over.** **Not possible.** The loop is looking at it. Collect first, then add.

```baml
for (borrow x in prices) {
  prices.push(x);                 // error: `prices` is lent to the loop
}
```

**You want to give a value away inside a loop.** **Not possible** if it was declared outside. The second time around it would be gone. Let the function change the value in place instead.

```baml
while (quantity > 0) {
  archive(own prices);            // error: `prices` is given away again on the next pass
  quantity -= 1;
}
```

To walk two lists together, loop over a `zip` ([section 4.2](#42-two-sources-and-views)).

### 3.12 `match`, and leaving early

**The idea.** Nothing new. Each arm borrows or takes what it names, like any other line. After the `match`, a value is dead if any arm that got there gave it away.

**Simplest form.** `if (borrow c: Circle = shape) { ... }` is the same thing with one arm.

```baml
class Circle { mut points: int[] }
class Square { mut sides: int[] }

own shape: Circle | Square = Circle { points: [1] };
match (shape) {
  borrow mut c: Circle => { c.points.push(2); },
  borrow s: Square => { print(s.sides); }
}
print(shape);                     // ok
```

**You want to replace the whole while an arm has a case of it.** **Not possible.** Otherwise `c` could turn into a `Square`.

```baml
class Circle { mut points: int[] }
class Square { mut sides: int[] }

own shape: Circle | Square = Circle { points: [1] };
match (shape) {
  borrow c: Circle => {
    shape = Square { sides: [] };  // error: `shape` is lent to `c`
    print(c);
  },
  _ => {}
}
```

**You want a condition on an arm.** The condition may only look at what the arm owns. When it says no, the next arm gets the value.

```baml
match (prices) {
  own p if archive_all(own p) => {},   // error: `p` can only be looked at here
  own p if p.length() > 3 => { archive(own p); },
  own p => { print(p); }
}
```

**You want to give a value away and leave.** `break`, `continue` and `return` run every `defer` on the way out ([section 3.14](#314-cleaning-up-with-defer)). A path that leaves doesn't count for the lines it skips.

```baml
while (quantity > 0) {
  if (prices.length() > 3) {
    archive(own prices);
    break;
  }
  prices.push(quantity);          // ok: we only get here if `prices` is still ours
}
print(prices);                    // error: `prices` may have been given away before the `break`
```

### 3.13 Clone

**The idea.** A second value is something you ask for. Only things that can't change are copied silently ([section 3.1](#31-one-owner)). Everything else needs `clone()`, and only a type that implements `Clone` has it. A list or a map has it when everything inside does.

**You want to clone your own class.** Say that it can be.

```baml
class Address {
  city: string

  implements Clone {}             // the compiler writes `clone`, field by field
}

own home = Address { city: "Oslo" };
own work = home.clone();          // ok
own other = cart.clone();         // error: `Cart` does not implement `Clone`
```

The compiler writes `clone` only if every field can be cloned and the class has no `drop` ([section 3.15](#315-a-class-with-a-drop)). Two copies of an open file would close it twice. If such a class should be clonable anyway, write `clone` yourself, and say what a second one means.

**You want to clone in a generic function.** Ask for it in the signature. A bare `T` could be anything, so it can't be cloned.

```baml
function twice<T extends Clone>(value: T) -> T[] {
  [value.clone(), value.clone()]  // ok
}

function again<T>(value: T) -> T {
  value.clone()                   // error: `T` does not implement `Clone`
}
```

**You want to find out while running.** `match` on it. This works for `unknown` too, and for a `T` whose signature says nothing.

```baml
function keep_if_possible<T>(value: T) -> bool {
  match (value) {
    borrow c: Clone => {
      own kept = c.clone();       // ok
      return true;
    },
    _ => { return false; }
  }
}
```

### 3.14 Cleaning up with `defer`

**The idea.** `defer` says "run this at the end of the block, whatever happens". That includes a throw and a cancelled task ([section 7.5](#75-when-something-goes-wrong)).

**Simplest form.**

```baml
own prices = [1, 2];
defer { print(prices); }
prices.push(3);                   // prints [1, 2, 3] at the end
```

**You want to know the order.** Newest first. At the end of a block, its names end and its `defer` blocks run in one reverse order. So a `defer` can use every name declared above it.

**You want to give away something a `defer` uses.** **Not possible,** and neither is dropping it. The `defer` still has to run. From the line you write it, it holds on to every name it uses. You can still look at them, change them, borrow them and lend them.

```baml
own prices = [1, 2];
defer { print(prices); }
archive(own prices);              // error: a `defer` above still needs `prices`
```

Two things fix it. Give away a clone, or let the `defer` do the giving. A `defer` may give a value away if no earlier `defer` needs it.

```baml
own prices = [1, 2];
defer { archive(own prices); }    // ok
prices.push(3);
```

**You want a `defer` to change something that's already lent.** **Not possible.** It has to be valid on the line where you write it, because the very next line might throw.

```baml
borrow x = prices;
defer { prices.push(1); }         // error: `prices` is lent to `x`
drop x;
```

**You want to know what happens when cleanup throws.** The rest of the cleanup still runs. If an error was already on its way, the new one takes its place, and the old one is its `cause`: `catch (e, ctx)` finds it in `ctx.cause`. BAML does this today, and it stays.

What a `defer` may touch after a `lend` is in [section 4.4](#44-cleanup-after-a-loan).

### 3.15 A class with a `drop`

**The idea.** A class can clean up after itself, such as writing out a log. Its `drop` runs once, when the object ends. It replaces `baml.Cleanup`, which today runs when the garbage collector finds the object, not when its owner ends.

**Simplest form.**

```baml
class Log {
  mut lines: int[]

  implements baml.Drop {
    function drop(last self) -> void throws never {
      print("writing", self.lines);
    }
  }
}

own log = Log { lines: [1, 2] };
drop log;                         // its `drop` runs here
```

`last` is `own` with one limit: you can't give it away. You're the last owner, so `self` always ends here. Its fields go away, and its `drop` doesn't run again. Only `drop` can use `last`, and only on `self`.

A `drop` works as the owner of the whole object. Most of what follows comes from that.

| If a class has a `drop`, you | | Because |
| --- | --- | --- |
| can | borrow it, or its parts, to look or to change | it still has one owner |
| can | give it away, or put it in a list or another object | the new owner ends it |
| can | keep it in a view, owned or borrowed | the view has no `drop` of its own |
| can | build it under `borrow`, from new or given parts | it owns everything in it |
| can | lend it, even if this function made it | it waits for the caller ([section 4.4](#44-cleanup-after-a-loan)) |
| can't | build it from borrows | `drop` could change what isn't its own |
| can't | take it apart, or spread a piece that would be taken | `drop` needs all of it |
| can't | leave `implements Clone {}` empty | two copies would clean up twice |
| can't | give `self` away inside `drop` | it would outlive its own cleanup |
| can't | drop it while it's lent, or while a `defer` needs it | someone still uses it |

**You want to know when it runs.** Where the owner ends: at the end of its block, at `drop x`, or when you put a new value in its place. Names and `defer` blocks end in one reverse order.

```baml
class Ticket {
  id: int

  implements baml.Drop {
    function drop(last self) -> void throws never {
      print("closed", self.id);
    }
  }
}

own first = Ticket { id: 1 };
defer { print("almost done"); }
own second = Ticket { id: 2 };
second = Ticket { id: 3 };        // closed 2: the old ticket ends here
print("working");                 // then: closed 3, almost done, closed 1
```

If you gave the object away, it ends with its new owner instead. In a `global` it never runs ([section 9](#9-global-variables)).

**You want to call it yourself.** Call it like any function that takes `own self`. It uses the object up, so it does the same as `drop log`.

```baml
class Log {
  lines: int[]

  implements baml.Drop {
    function drop(last self) -> void throws never {
      print("writing", self.lines);
    }
  }
}

function peek(log: Log) -> void {
  log.drop();                     // error: `log` is borrowed, not owned
}

own log = Log { lines: [1, 2] };
log.drop();                       // its `drop` runs here, once
print(log.lines);                 // error: `log` was given away
```

**You want to know what happens to the objects inside it.** The object's own `drop` runs first, because it may still need its fields. Then the fields end, in the order the class declares them.

```baml
class Ticket {
  id: int

  implements baml.Drop {
    function drop(last self) -> void throws never {
      print("closed", self.id);
    }
  }
}

class Trip {
  there: Ticket
  back: Ticket

  implements baml.Drop {
    function drop(last self) -> void throws never {
      print("trip over", self.there.id);
    }
  }
}

own trip = Trip { back: Ticket { id: 2 }, there: Ticket { id: 1 } };
drop trip;                        // trip over 1, closed 1, closed 2
```

**You want to borrow something that has a `drop`.** That's fine, to look or to change. It just can't end while you do.

```baml
class Log {
  mut lines: int[]

  implements baml.Drop {
    function drop(last self) -> void throws never {
      print("writing", self.lines);
    }
  }
}

own log = Log { lines: [1, 2] };
borrow mut lines = log.lines;
lines.push(3);                    // ok
drop log;                         // error: `log.lines` is lent to `lines`
print(lines);
```

**You want to build one from borrows.** **Not possible.** A `drop` works as the owner. In a view, it could empty or close things that belong to somebody else.

```baml
class Wrapper {
  mut first: Item[]
  mut second: Item[]

  implements baml.Drop {
    function drop(last self) -> void throws never {
      self.first = [];
    }
  }
}

function look(a: Item[], b: Item[]) -> void {
  borrow x = Wrapper { first: a, second: b };  // error: `Wrapper` has a `drop`, so it must own `first`
}

borrow y = Wrapper { first: [], second: [] };  // ok: it owns everything in it
```

`look` promised only to look at `a`, and the `drop` would have emptied it. So every field of a class with a `drop` must be owned when you build it, under `borrow` and `borrow mut` alike. All of these count as borrowing:

- naming a value that doesn't copy silently
- naming an `int` for a `mut` field, which lends the `int` instead of copying it
- something a function lent you ([section 4](#4-loans))
- a closure that borrows ([section 6](#6-closures))
- a spread that borrows

It's an error even if this `drop` only looks. Otherwise, changing the inside of a `drop` could break the code that uses the class. To clean up after a view, use a function with a `defer` ([section 4.4](#44-cleanup-after-a-loan)).

**You want a view of something that has a `drop`.** That works. The view has no `drop` of its own, so it may own such an object or borrow it.

```baml
class Log {
  mut lines: int[]

  implements baml.Drop {
    function drop(last self) -> void throws never {
      print("writing", self.lines);
    }
  }
}

class Page {
  log: Log
  prices: int[]
}

own log = Log { lines: [1, 2] };
borrow page = Page { log: log, prices: prices };
drop page;                        // nothing is written: `page` only borrowed `log`
borrow other = Page { log: Log { lines: [9] }, prices: prices };
drop other;                       // writing [9]: `other` owned this one
```

**You want to take one apart, or spread it.** **Not possible.** Its `drop` needs all of it. Borrow its parts. A spread is fine if every piece it still needs copies silently, because then nothing is taken.

```baml
class Log {
  mut lines: int[]
  name: string

  implements baml.Drop {
    function drop(last self) -> void throws never {
      print("writing", self.lines);
    }
  }
}

own log = Log { lines: [1, 2], name: "sales" };
own fresh = Log { ...log, lines: [] };  // ok: `name` is copied, `log` is whole
own Log { lines } = log;          // error: `Log` has a `drop`
```

**You want to clone one.** Write `clone` yourself ([section 3.13](#313-clone)).

**You want a part of one to leave its block.** **Not possible** if only a borrow keeps it alive. Its `drop` runs where that name ends, and the part goes with it ([section 3.6](#36-how-long-things-live)).

**You want `drop` to keep the object alive.** **Not possible.** The object would outlive its own cleanup.

```baml
class Report {
  mut lines: int[]

  implements baml.Drop {
    function drop(last self) -> void throws never {
      own kept = self;            // error: this is the last owner of `self`
      print(kept.lines);
    }
  }
}
```

**You want a `drop` to report to something shared.** It can't borrow the thing, so give the object its own handle to a `Mutex` ([section 7.3](#73-sharing-with-a-mutex)).

Closures and tasks that take such an object are in [section 6.1](#61-making-one) and [section 7.2](#72-working-with-tasks).

---

## 4. Loans

### 4.1 Lending a piece of an argument

**The idea.** A function can return only what it owns. To hand back a piece of an argument, it **lends** it. Picture the function's body written out at the call: the caller gets that exact place.

`lend` ends the function, like `return`. Nothing after it runs. Only the cleanup waits ([section 4.4](#44-cleanup-after-a-loan)).

**Simplest form.** The signature says `lends { ... }`. That's the **clause**: it lists what stays locked while the caller has the loan.

```baml
class Wishlist {
  mut items: Item[]
  customer: string

  function item(self, index: int) -> Item lends { self.items } {
    lend self.items[index]
  }
}
```

**You want to return the piece without `lend`.** **Not possible.** Returning means giving it away.

```baml
function featured(cart: Cart) -> Item {
  cart.items[0]                   // error: `cart.items` still owns it, use `lend`
}
```

**You want the caller to be able to change it.** Write `lends mut`. The value must come from something this function may change.

```baml
function first_item(mut cart: Cart) -> Item lends mut { mut cart.items } {
  lend cart.items[0]
}

borrow mut item = first_item(mut cart);
item.name = "Lamp";               // ok
```

**You want to know where `mut` goes.** There are two places, and they say two different things.

| Signature | The caller may | What's in the braces is |
| --- | --- | --- |
| `lends { a }` | look at the result | open for looks |
| `lends mut { mut a }` | change the result | locked completely |
| `lends mut { a }` | change the result | open for looks |
| `lends { mut a }` | look at the result | locked completely |

- **`mut` before the braces** is about the result: may the caller change it?
- **`mut` inside the braces** is about that source: is it locked even for looks?

Most functions use the first two rows. The third is `zip`: the caller steps the pair along, while the lists are only looked at. The fourth is for a function whose cleanup will change something the caller only looks at.

**You want to know what is locked while you hold it.** Read the braces. Your own `borrow` or `borrow mut` decides only what *you* may do.

```baml
borrow item = cart.item(0);       // `item` lends mut { mut self.items }
print(cart.customer);             // ok: `customer` isn't in the braces
print(cart.items);                // error: `cart.items` is lent to `item` for change
drop item;
print(cart.items);                // ok
```

**You want to change through a plain `borrow`.** **Not possible,** even when the loan would allow it.

```baml
borrow item = cart.item(0);
item.name = "Lamp";               // error: `item` was borrowed without `mut`
```

**You want to lend a frozen field for change.** **Not possible.** Every `mut` place in the clause must be made of `mut` fields.

**You left a source out of the clause.** The caller would think `b` is free, and change it while holding a borrow of it.

```baml
function pick(a: int[], b: int[]) -> int[] lends { a } {
  if (a.length() < b.length()) {
    lend a
  } else {
    lend b                        // error: `b` isn't in `lends { a }`
  }
}
```

**You want to pass on a loan you were given.** Lend it on. The clause names your own parameter.

```baml
function featured(mut cart: Cart) -> Item lends mut { mut cart.items } {
  lend cart.item(0)
}
```

### 4.2 Two sources, and views

**The idea.** A clause can list several places. All of them stay locked until the caller is done, whichever one the result came from.

**You want to lend one of two things.** List both. The caller can't know which came back, so both are locked.

```baml
function shorter<T>(a: T[], b: T[]) -> T[] lends { a, b } {
  if (a.length() < b.length()) {
    lend a
  } else {
    lend b
  }
}

borrow x = shorter(prices, sale);
sale.push(1);                     // error: `sale` is lent to `x`
print(x);
```

**You want to know what a borrow holds on to.** Sources add up through a call too ([section 3.6](#36-how-long-things-live)). Lending a local borrow passes on where it came from.

```baml
own a = [1];
own b = [2];
borrow x = shorter(a, b);         // sources of `x`: a, b
borrow y = x;                     // sources of `y`: x, and so a, b
drop a;                           // error: `a` is lent to `x`
print(y);
```

**You want a function to build a view for its caller.** Lend it. Write `lends mut`, because the caller will step it.

```baml
function zip<T>(a: T[], b: T[]) -> Zip<T, T> lends mut { a, b } {
  borrow mut z = Zip { first: a, second: b, curr: 0 };
  lend z
}

borrow mut z = zip(prices, sale);
z.curr += 1;                      // ok
```

**You want to know why `mut` goes before the braces.** `lends { a, b }` says the *sources* are only looked at. It can't also say whether the *result* may change. Without the mark, these two would have the same signature, and one of them would let a caller change something it was only shown.

```baml
function fresh(a: int[], b: int[]) -> Zip<int, int> lends mut { a, b } {
  borrow mut z = Zip { first: a, second: b, curr: 0 };
  lend z                          // ok: made here, nobody else can see it
}

function same(z: Zip<int, int>) -> Zip<int, int> lends mut { z } {
  lend z                          // error: `z` is only a look, the result says `mut`
}
```

A view that only looks can't be lent as one that changes, either.

```baml
class Halves {
  mut left: int[]
  mut right: int[]
}

function both(mut prices: int[]) -> Halves lends mut { mut prices } {
  borrow t = Halves { left: prices, right: prices };  // ok: two looks
  lend t                          // error: `t` is only a look, the result can change
}
```

The clause has to be honest too. If the result can change a source, that source is marked `mut`.

```baml
function open_writer(mut prices: int[]) -> Writer lends mut { prices } {
  borrow mut writer = Writer { list: mut prices, at: 0 };
  lend writer                     // error: `writer` can change `prices`, write `lends mut { mut prices }`
}
```

**You want to walk two lists together.** Loop over a `zip`. `Zip` implements `iter`, whose `next` takes `mut self` and lends from `first` and `second`.

```baml
borrow mut z = zip(prices, sale);
for (borrow (a, b) in z) {
  print(a, b);
}
```

Each pair is lent from `z`, so it ends before `next` runs again. You can't keep one pair while asking for another.

### 4.3 Lending something you made

**The idea.** A function may lend its own values too. They wait for the caller, and nothing of the caller's is locked.

**You want to lend something you made here.** Lend it. The value stays alive until the caller is done, then goes away. The clause is empty, because nothing of the caller's is locked.

```baml
function make() -> int[] lends { } {
  own out = [1, 2];
  lend out                        // ok: `out` waits for the caller
}

borrow x = make();
print(x);
own y = make();                   // error: this is a borrow, it can't be kept
```

If the caller should keep it, return it instead. An `own` parameter works the same way: it is yours, so you can lend it, and it never goes in the clause.

**You want a block to lend.** **Not possible.** `lend` always ends the function, also when you write it inside a block. What you lend from there waits for the caller, like any value of the function. The line after the block never gets it: for that line, the block's names have ended at the `}`. Declare the value outside the block, or move the block into a function that lends.

**You want to use a loan without naming it.** It ends with the call it was passed to.

```baml
print(make());                    // over when `print` returns
```

**You want to chain calls that lend.** It works. Values without a name last until the statement ends, so the chain may end in anything you own. Only *keeping* the last link needs names. `(x) -> { x > 9 }` is a function written in place ([section 6](#6-closures)).

```baml
class Filter {
  list: int[]
  keep: (int) -> bool

  function all(self) -> int[] {
    self.list.clone()             // a real one would call `keep`
  }
}

function filter(list: int[], keep: (int) -> bool) -> Filter lends { list, keep } {
  lend Filter { list: list, keep: keep }
}

own big = filter(prices.clone(), (x) -> { x > 9 }).all();  // ok: the unnamed list lasts to the `;`
borrow f = filter(prices.clone(), (x) -> { x > 9 });  // error: the list has no name, so it ends at the `;`
```

**You want to keep a piece of something you never named.** **Not possible.** Name it first. The name is what keeps it alive.

```baml
borrow a = zip(prices, sale).first;  // error: name what this came from first
borrow z = zip(prices, sale);
borrow b = z.first;               // ok: `z` can't end before `b`
```

### 4.4 Cleanup after a loan

**The idea.** After a `lend`, the function has ended, but its own values and its `defer` blocks wait. They end when the caller's borrow does: at `drop`, or at the end of the block. So the caller always holds something that's still alive.

**You want to clean up after your *caller* is done.** Write a `defer` and `lend`.

```baml
class Settings {
  mut currency: string
}

class ConfigFile {
  mut settings: Settings
  mut saved: string

  function save(mut self) -> void {
    self.saved = self.settings.currency;
  }
}

function edit(mut file: ConfigFile) -> Settings lends mut { mut file } {
  defer { file.save(); }
  lend file.settings
}

own file = ConfigFile { settings: Settings { currency: "USD" }, saved: "USD" };
borrow mut settings = edit(mut file);
settings.currency = "EUR";
print(settings.currency);         // EUR, but nothing is saved yet
drop settings;                    // the `defer` runs here
print(file.saved);                // EUR
```

**You want to lend something that has a `drop`.** Lend it like anything else you made. Its `drop` runs when the caller is done.

```baml
class Log {
  mut lines: int[]

  implements baml.Drop {
    function drop(last self) -> void throws never {
      print("writing", self.lines);
    }
  }
}

function open_log() -> Log lends mut { } {
  own log = Log { lines: [] };
  lend log
}

borrow mut log = open_log();
log.lines.push(1);
drop log;                         // writing [1]
```

**You want to know what a `defer` may touch.** Anything the function could, as long as the clause lists it. It runs later, so the caller has to keep that place untouched until then.

```baml
class Settings {
  mut currency: string
}

class ConfigFile {
  mut settings: Settings
  mut saved: string

  function save(mut self) -> void {
    self.saved = self.settings.currency;
  }
}

function edit(mut file: ConfigFile) -> Settings lends mut { mut file.settings } {
  defer { file.save(); }          // error: this runs after the loan ends and needs all of `file`, write `lends mut { mut file }`
  lend file.settings
}
```

**You want to know the order after a loan.** Everything runs in reverse. The caller's borrow ends first. Then the function's names end and its `defer` blocks run, last one first. A `defer` can use every name declared above it. It can't `lend`, and it can't start a task without its own `scope` ([section 7.2](#72-working-with-tasks)).

```baml
function order_lines() -> int[] lends mut { } {
  own lines = [1, 2];
  defer { print(lines); }         // 2nd: `lines` is still here
  defer { lines.push(3); }        // 1st
  lend lines
}                                 // 3rd: `lines` goes away
```

**You are holding another function's loan when you `lend`.** Its cleanup may still have to run, and you can't see whether it does. So it counts as part of your own cleanup: `drop` it first, or list what it holds.

```baml
function discounts(mut cart: Cart, prices: int[]) -> int[] lends { prices } {
  borrow item = cart.item(0);
  print(item);
  lend prices                     // error: `item` ends after the loan, drop it or add `mut cart.items` to `lends`
}
```

**You want to clean up after a view.** The view can't have a `drop` of its own ([section 3.15](#315-a-class-with-a-drop)). Lend it from a function with a `defer`. The signature then says what the cleanup may touch.

```baml
class Editor {
  mut items: Item[]
}

function edit(mut cart: Cart) -> Editor lends mut { mut cart.items } {
  borrow mut editor = Editor { items: mut cart.items };
  defer { print("saved", editor.items); }
  lend editor
}

borrow mut editor = edit(mut cart);
editor.items[0].name = "Lamp";
drop editor;                      // the `defer` runs here
```

**You want to catch an error from that cleanup.** It surfaces in the caller, where the borrow ends. Put the borrow in a block and catch there: `{ borrow x = f(); ... } catch (e) { ... }`. A `catch` on the call alone is too early, because the cleanup hasn't run yet.

**You want the signature to show that cleanup is waiting.** It doesn't. It shows what is locked, and that's all the caller needs to stay safe.

---

## 5. Testing it with `binding_lifetime`

**The idea.** `binding_lifetime x` says what you may do with `x` on that line, by all the rules so far. The compiler fills in the answer, so it costs nothing while running, and asking doesn't count as using the name. It's there for tests.

**Simplest form.**

```baml
borrow mut items = cart.items;
print(binding_lifetime cart);     // Blocked: lent to `items` for change
print(binding_lifetime items);    // BorrowMut, depends on `cart.items`
drop items;
print(binding_lifetime cart);     // Owns
```

It gives a `reflect.BindingLifetime`: a `level`, `depends_on` (what it borrows from) and a `reason` when something is in the way. The level, a `reflect.BindingLevel`, is the most you may do on that line:

| Level | You may |
| --- | --- |
| `Owns` | give it away |
| `BorrowMut` | change it |
| `Borrows` | look at it |
| `Blocked` | do nothing until a borrow ends |
| `DoesNotExist` | do nothing, it was given away or dropped |

**You want a test to check it.** Compare the parts you care about.

```text
test "changing the items locks the cart" {
  own cart = Cart.new(own Item { name: "Mug" });
  borrow mut items = cart.items;

  assert.equal((binding_lifetime cart).level, reflect.BindingLevel.Blocked);
  assert.equal((binding_lifetime items).depends_on, ["cart.items"]);
  drop items;
  assert.equal((binding_lifetime cart).level, reflect.BindingLevel.Owns);
}
```

**You want to test that a value was given away.** Ask for the old name.

```baml
own sale = prices;
print(binding_lifetime prices);   // DoesNotExist: was given to `sale`
print(binding_lifetime sale);     // Owns
```

**You want to test what your function locks.** Hold its result, and ask about the arguments. If someone changes the clause later, this test fails.

```baml
borrow x = shorter(prices, sale);
print(binding_lifetime x);        // Borrows, depends on `prices` and `sale`
print(binding_lifetime sale);     // Borrows: lent to `x`
drop x;
print(binding_lifetime sale);     // Owns
```

**You want to test that the clause wins over your own `borrow`.** `cart.item` lends with `mut` inside the braces, so a plain `borrow` still blocks the items ([section 4.1](#41-lending-a-piece-of-an-argument)).

```baml
borrow item = cart.item(0);
print(binding_lifetime item);          // Borrows, depends on `cart.items`
print(binding_lifetime cart.items);    // Blocked: lent to `item`
print(binding_lifetime cart.customer);  // Borrows: a frozen field is only a look
```

**You want to test what a `defer` holds.** You can still change it, but not give it away ([section 3.14](#314-cleaning-up-with-defer)).

```baml
defer { print(prices); }
print(binding_lifetime prices);   // BorrowMut
```

**You want to know what it says in a loop or a `defer`.** The least you have on any pass.

**You want to use the answer to unlock something.** **Not possible.** A line inside `if (level == ...)` is checked as usual. The rules are the same in a test and outside it.

It works the same for the closures and tasks below. What they hold is lent to them.

---

## 6. Closures

**The idea.** A closure uses names from around it. Making one **borrows** those names, so a closure is a view whose fields are the names it uses. Everything [section 3.8](#38-objects-and-lists-made-of-borrows) says about views holds here.

`| |` before the body lists what the closure changes or takes. Anything else it uses is a look, at just the field it names. Numbers and strings are copied in.

| The closure | Its type | Who may call it |
| --- | --- | --- |
| only looks | `(int) -> void` | anyone, many at once |
| lists a `mut` | `mut (int) -> void` | one caller at a time |
| gives away or drops something it took | `once (int) -> void` | its owner, one time |

### 6.1 Making one

**Simplest form.** Pass it straight in. The borrow ends with the call. A closure written in place needs no mark.

```baml
prices.for_each((x) -> { print(cart, x); });  // looks at `cart`
```

**You want it to change a local.** List the local as `mut`.

```baml
prices.for_each((x) -> |mut total| { total += x; });
print(total);                     // ok: the borrow ended with the call
```

**You forgot to list it.** The list is what keeps other code out while the closure is open.

```baml
prices.for_each((x) -> { total += x; });  // error: write `|mut total|`
```

**You want to name it.** It borrows, so it is a `borrow`. It locks what it uses, exactly like a view.

```baml
borrow report = () -> { print(cart); };
report();
cart.rename(0, "Lamp");           // error: `cart` is lent to `report`
report();
```

**You want to name one that changes something.** That is a `borrow mut`, because calling it changes what it holds.

```baml
borrow mut add = (x: int) -> |mut total| { total += x; };
add(1);
print(total);                     // error: `total` is lent to `add` for change
drop add;
print(total);                     // ok
```

**You want to store it.** Then it must own everything it uses.

```baml
own report = () -> |own cart| { print(cart); };
report();
report();                         // ok: it only looks at what it owns
print(cart);                      // error: `cart` was given to `report`
```

**You want to store one that borrows.** **Not possible.** It is a view, and a view can't be owned.

```baml
own report = () -> { print(cart); };  // error: this closure borrows `cart`
```

**You want to return one that borrows.** Lend it, like any view.

```baml
function renamer(mut cart: Cart) -> (mut (string) -> void) lends mut { mut cart } {
  borrow mut f = (name: string) -> |mut cart| { cart.rename(0, name); };
  lend f
}
```

**You want it to give away something it took.** Calling it uses it up, so it must be owned. Dropping counts too: a second call would find nothing there.

```baml
own finish = () -> |own prices| { archive(own prices); };
finish();
finish();                         // error: `finish` was used up by the first call
```

**You want it to keep something that has a `drop`.** Then the closure is the owner. The `drop` runs when the closure ends, not after each call.

```baml
class Log {
  mut lines: int[]

  implements baml.Drop {
    function drop(last self) -> void throws never {
      print("writing", self.lines);
    }
  }
}

own log = Log { lines: [1, 2] };
own show = () -> |own log| { print(log.lines); };
show();
show();
drop show;                        // writing [1, 2]
```

**You want to clone a closure.** **Not possible.** You can't see what's inside it, and it may hold something with only one owner. Write a second closure.

```baml
own report = () -> |own cart| { print(cart); };
own second = report.clone();      // error: a closure does not implement `Clone`
```

**You want to change the list it is walking.** **Not possible.** The list is already lent to the call.

```baml
prices.for_each((x) -> |mut prices| { prices.push(x); });  // error: `prices` is lent for change in the same call
```

**You want it to keep its own changing state.** **Not possible.** What a closure owns is frozen. Use a class with a `mut` field and a `mut self` method.

### 6.2 Which function fits which

**You want to know what a function will do with your closure.** Its parameter type is a promise.

```baml
function call_twice(mut step: mut (int) -> void) -> void {
  step(2);
  step(1);
}

call_twice((n: int) -> |mut total| { total += n; });  // ok: one call after another
```

A closure that does less fits, as a look or an `own`. One that only looks can go where a `mut` or `once` is asked for. Lent with `mut`, it needs the exact type, like everything else ([section 10.1](#101-unions-unknown-and-generics)).

```baml
function swap_it(mut f: once () -> void, own list: Item[]) -> void {
  f = () -> |own list| { archive(own list); };
}

own hello = () -> { print("hi"); };
swap_it(mut hello, own new_items);  // error: `hello` can be called many times, `f` only once
```

`swap_it` could leave a one-time closure in `hello`, and the second `hello()` would use a list that is gone.

**You want to pass a changing closure where a looking one is asked for.** **Not possible.** The function never promised to call it one at a time. This one calls it from two tasks at once ([section 7](#7-structured-concurrency)).

```baml
function notify(say: (int) -> void) -> void {
  scope {
    spawn { say(1); };
    spawn { say(2); };
  }
}

notify((n: int) -> { print(n, cart); });  // ok: it only looks
notify((n: int) -> |mut total| { total += n; });  // error: this closure changes something, the type says it only looks
```

**You want to know which function fits which.** A function fits when it asks for no more, and promises no less, than the type says.

| Part | What fits |
| --- | --- |
| who may call it | looks fits `mut`, and `mut` fits `once`. Never the other way |
| a parameter's type | the same or wider: `(int \| string) -> void` fits `(int) -> void`. For a `mut` parameter, exactly the same |
| a parameter's mark | the same |
| a parameter with a default | may be left out of the type |
| the result | the same or narrower. After `lends mut`, exactly the same |
| `throws` | the same or fewer |
| `lends` | the same clause |

All of this holds for a function you give away or lend as a look. **Lent with `mut`, the type must be exactly the same,** because the other side could put a different function there. So a named closure that only looks can't be lent as a `mut` one. Wrap it in a new one:

```baml
function call_two_times(mut step: mut (int) -> void) -> void {
  step(2);
  step(1);
}

own show = (n: int) -> { print(n); };
call_two_times(mut show);              // error: `show` only looks, `step` may change things
call_two_times((n: int) -> { show(n); });  // ok: a new closure
```

---

## 7. Structured concurrency

**The idea.** `spawn` starts a closure that runs alongside your code. It borrows like any closure. That's only safe if the task is finished before those borrows end. So every task lives in a **`scope`**, and a scope doesn't end until all its tasks have.

```baml
scope {
  own a = spawn { cart.count() };
  own b = spawn { cart.count() };
  print(await a, await b);
}
```

### 7.1 What a scope promises

1. **No task outlives it.** When you're past the `}`, every task started inside is done. This holds for a normal end, a throw, and a cancel.
2. **Borrows come back only then.** What a task borrowed stays borrowed until the `}`. Awaiting the task doesn't end it sooner.
3. **No data races.** "Many looks or one change" now holds between tasks too, so a race can't be written.
4. **No lost errors.** A failure comes out at the `await`. If nobody awaited, it comes out at the `}`.
5. **Scheduling can't change the answer.** Tasks may run on one worker or a hundred, and move between them. Without locks, channels, errors or background tasks, the result is the same every time.
6. **It tells you when it's stuck.** If no task in the scope can ever move again, the scope throws instead of hanging.

### 7.2 Working with tasks

**You want a task's result.** `spawn` gives you a future, an ordinary owned value. `await` uses it up.

```baml
scope {
  own job = spawn { cart.count() };
  own how_many = await job;
  print(await job);               // error: `job` was given to `await`
}
```

To use the result in several places, own it once and borrow it.

**You want one task to change something.** List it as `mut`. That task is its only user until the scope ends.

```baml
scope {
  spawn |mut prices| { prices.push(1); };
}
print(prices);                    // ok
```

**You want two tasks to change two fields.** Fields lock separately here too.

```baml
class Warehouse {
  mut mugs: int[]
  mut lamps: int[]
}

own warehouse = Warehouse { mugs: [], lamps: [] };
scope {
  spawn |mut warehouse.mugs| { warehouse.mugs.push(1); };
  spawn |mut warehouse.lamps| { warehouse.lamps.push(2); };  // ok: a different field
}
```

**You want to give a task its own data.** List it as `own`.

```baml
scope {
  spawn |own prices| { archive(own prices); };
  print(prices);                  // error: `prices` was given to the task
}
```

**You want one task per element.** Take each element, and give it to its task.

```baml
scope {
  for (own item in new_items) {
    spawn |own item| { print(item); };
  }
}
```

**You want to give a task something that has a `drop`.** The task becomes its owner. The `drop` runs when the task ends, so before the scope does.

```baml
class Log {
  mut lines: int[]

  implements baml.Drop {
    function drop(last self) -> void throws never {
      print("writing", self.lines);
    }
  }
}

own log = Log { lines: [1, 2] };
scope {
  spawn |own log| { log.lines.push(3); };
}
print("done");                    // writing [1, 2, 3], then done
```

If the task only borrowed it, you can't drop it until the scope ends.

**You want to `spawn` without a `scope`.** **Not possible.** Someone has to wait for it. A closure body, a task body and a `defer` each count as their own function, so they need their own.

```baml
scope {
  borrow go = () -> { spawn { print(cart); }; };  // error: this closure has no `scope` of its own
}
```

**You want to change what a task is looking at.** **Not possible** until the scope ends, even if you awaited the task.

```baml
scope {
  own a = spawn { cart.count() };
  cart.rename(0, "Lamp");         // error: `cart` is lent to a task until the scope ends
}
cart.rename(0, "Lamp");           // ok
```

**You want to let two tasks change one thing.** **Not possible** without a `Mutex` ([section 7.3](#73-sharing-with-a-mutex)). It would be a data race.

```baml
scope {
  spawn |mut prices| { prices.push(1); };
  spawn |mut prices| { prices.push(2); };  // error: `prices` is lent to a task for change
}
```

A loop counts too. A task from the first pass is still running on the second.

```baml
scope {
  while (quantity > 0) {
    spawn |mut prices| { prices.push(1); };  // error: the task from the last pass still has `prices`
    quantity -= 1;
  }
}
```

**You want to lend a task something made inside its scope.** **Not possible.** It would end before the scope has finished waiting. Give it away, or make it before the scope.

```baml
scope {
  own batch = [1, 2];
  spawn { print(batch); };        // error: `batch` ends before the task might
}
```

**You want to change something in a `defer` that a later task is using.** **Not possible.** The `defer` runs before the scope waits. Move it outside the scope.

```baml
scope {
  defer { prices.push(1); }       // error: `prices` is lent to a task until the scope ends
  spawn { print(prices); };
}
```

**You want to clone a future.** **Not possible.** Its result has one owner. Await it, then clone the result.

```baml
scope {
  own job = spawn { [1, 2] };
  own twin = job.clone();         // error: a future does not implement `Clone`
}
```

### 7.3 Sharing with a `Mutex`

**You really do want two tasks to change the same thing.** Put it in a `Mutex`. Tasks can all look at it, so they can all lock it. For a background task, give it `sold.clone()`, which is another handle to the same box. `lock()` lends you what's inside, and the lock opens when that borrow ends.

```baml
own sold = Mutex.new(0);
scope {
  spawn { borrow mut count = sold.lock(); count += 1; };
  spawn { borrow mut count = sold.lock(); count += 1; };
}
```

Its signature is `lock(self) -> T lends mut { self }`: you look at the handle, and get something you may change. Only the built-in `Mutex` can do that for a value that already exists, because it checks at run time. Waiting for a lock pauses the task, never the worker.

**You want to hold on to a piece of what's inside.** Name the lock first. The name is what keeps it locked.

```baml
own shared = Mutex.new(Cart { items: [item], customer: "Ada" });
borrow mut c = shared.lock().items[0];  // error: name the lock first
borrow mut inside = shared.lock();
borrow mut d = inside.items[0];   // ok: `inside` can't end before `d`
```

**You want a function to lend out something it locked.** It works like any other cleanup. The lock opens when the caller is done.

```baml
function open_cart(shared: Mutex<Cart>) -> Item[] lends mut { shared } {
  borrow mut inside = shared.lock();
  lend inside.items
}

own shared = Mutex.new(Cart { items: [item], customer: "Ada" });
borrow mut items = open_cart(shared);
items[0].name = "Poster";
drop items;                       // the lock opens here
```

**You want a `drop` to report to something shared.** Give the object its own handle to the `Mutex`. It can't borrow one ([section 3.15](#315-a-class-with-a-drop)), but a cloned handle is its own.

```baml
class Tracked {
  id: int
  log: Mutex<int[]>

  implements baml.Drop {
    function drop(last self) -> void throws never {
      borrow mut log = self.log.lock();
      log.push(self.id);
    }
  }
}

own log = Mutex.new([0]);
own tracked = Tracked { id: 1, log: log.clone() };
drop tracked;
print(log.lock());                // [0, 1]
```

**You want to smuggle a loan out of its block.** **Not possible.** The loan ends at the `}`, and a closure can't stretch it.

```baml
own shared = Mutex.new(Cart { items: [item], customer: "Ada" });
borrow peek = {
  borrow mut inside = shared.lock();
  () -> { print(inside.items); }  // error: the loan held by `inside` ends here
};
```

**You want to lock one `Mutex` twice.** **Not possible.** Locking again in the same task is an error when it runs, because two borrows would reach the same box.

**You want the compiler to rule out deadlocks.** **Not possible.** Two tasks can still each wait for the other's lock. You find out when it runs, not when it compiles ([section 7.5](#75-when-something-goes-wrong)).

### 7.4 Channels

**You want tasks to pass values along.** Use a channel. Sending gives the value away, so nobody shares it.

```baml
own inbox = Channel.new();
own tx = inbox.sender();
scope {
  spawn |own tx| { tx.send([1, 2]); };
  own reply = await inbox.receive();
}
```

### 7.5 When something goes wrong

**A task fails.** Leaving a scope by an error cancels its other tasks, waits for them, and only then ends the borrows.

**A task is cancelled.** It stops at the next place it waits: an `await`, a lock, a message, or the outside world. Its `defer`s run and its locks open. A cancel can't be caught, and it never interrupts a `defer`.

**Tasks are stuck.** For each waiting task, we ask who could wake it.

| Waiting for | Stuck when |
| --- | --- |
| a lock | the task holding it is stuck |
| `await` | the task it awaits is stuck |
| a scope's `}` | a task in that scope is stuck |
| a message, or a free place in a `Semaphore` | every other task is stuck too |
| the network, a timer, a process, the host | never, we can't know |

A stuck scope cancels its tasks and throws `baml.panics.Stuck` at the `}`. Its message says where each task waits. If a `defer` is what's stuck, its wait throws. This finds deadlocks and forgotten messages. It never fires for something that is only slow.

- **Only a circle throws.** If two tasks wait for each other and a third only waits for one of them, the third goes on once the circle is broken.
- **The innermost scope around the circle throws, when it gets to its `}`.** While its body still works, nothing is thrown. If the circle keeps the body itself from going on, the body's wait throws.
- **A cancel can still help.** A wait that a `CancelToken` can end isn't stuck while any other task can go on. So `with_timeout` around a lock you hold yourself throws `Timeout`, not `Stuck`.
- **A program inside another one may get a message from outside.** When a host, like a Python program, can call into your code, a wait for a message is never stuck.

**You want to stop a task that never waits.** **Not possible.** A loop that only computes doesn't notice a cancel, so its scope waits for it.

---

## 8. Process-level concurrency

**The idea.** Sometimes work should outlive the function that starts it, like emailing a receipt after the customer has their answer. It can't live in your `scope`, because your scope would wait.

So there is one scope around the whole program. It opens before `main` and closes after it. `global_spawn` starts a task there.

```baml
global_spawn |own prices| { print("saved", prices); };
print("this doesn't wait");
```

Nothing new had to be invented. It's a scope, and every task still has one. What's different is that **your function ends before it does**. So the task can't borrow from you, and it takes only what it owns.

### 8.1 What the process scope promises

1. **It waits.** When `main` returns, the program keeps going until its background tasks are done.
2. **It cleans up.** Their `defer`s run and their locks open, also on Ctrl-C, which cancels them.
3. **It tells you.** If a background task fails and nobody awaited it, the error is printed when the program ends.
4. **It doesn't hang on a dead end.** Once every task left is stuck, they are cancelled, with a note. This is quieter than an ordinary scope on purpose: a worker waiting for its next message is normal, not a bug.

While it waits, it says so on stderr, so it never mixes with your output.

```
Still waiting for 2 background tasks (10s):
  send_receipt  main.baml:42  waiting on the network
  sync_stock    main.baml:57  waiting for a message
```

### 8.2 Working in the background

**You want to hear back from a background task.** Keep its future and await it, or give it a channel.

```baml
own inbox = Channel.new();
own tx = inbox.sender();
global_spawn |own prices, own tx| { tx.send(own prices); };
own reply = await inbox.receive();
```

**You want tasks inside a background task.** Open a `scope` in it. Those tasks may borrow from it, like anywhere else.

```baml
global_spawn |own prices| {
  scope {
    spawn { print(prices); };
    spawn { print(prices); };
  }
};
```

**You want to borrow from the function that started it.** **Not possible.** Nothing would keep the value alive. Give it the value, a clone, or use a `global` ([section 9](#9-global-variables)).

```baml
global_spawn { print(cart); };   // error: a background task cannot borrow
global_spawn |mut prices| { prices.push(1); };  // error: a background task cannot borrow
```

**You want to give it a closure that borrows.** **Not possible.** Same reason. Write the closure so it owns what it uses.

**You want to leave a loop running and have the program end.** **Not possible.** A loop on a timer or the network might always have more to do, so the program waits for it. Give it a channel that tells it to stop.

**You want to outlive the program.** **Not possible.** Background means "after this function", not "after this program". For that, start another process.

**You want to survive `kill -9` or a power cut.** **Not possible.** Nothing gets to run then, `defer` included. Don't keep your only copy of something in a `defer`.

---

## 9. Global variables

**The idea.** A background task can't borrow from a function, because the function ends first. But something that lives as long as the program never ends first. So **anyone may borrow it, from anywhere, background tasks included.**

The word for that is `global`. It lives as long as the program, and everyone may only look.

**Simplest form.** Put it at the top of a file.

```baml
global MAX_ITEMS = 7;
global CURRENCIES = ["USD", "EUR"];

global_spawn { print(MAX_ITEMS, CURRENCIES); };  // ok
```

**You want something shared that changes.** Put it in a `Mutex`. The `global` itself never changes. The lock is what lets you change what's inside.

```baml
global sold = Mutex.new(0);

function sell() -> void {
  borrow mut count = sold.lock();
  count += 1;
}

global_spawn { sell(); };
sell();                           // ok: they take turns
```

**You want to lend from one.** The braces stay empty. A global is never locked for the caller, so there's nothing to list.

```baml
global CURRENCIES = ["USD", "EUR"];

function currencies() -> string[] lends { } {
  lend CURRENCIES
}
```

**You want to know what makes them safe.** Everyone only looks, so rule 2 holds without anyone checking. Rule 4 holds because nothing outlives the program.

**You want to change one.** **Not possible,** not even from a single task. A function you call could be changing it too, and its signature wouldn't tell you.

```baml
global table = [[1]];
borrow mut t = table;             // error: `table` is only a look
```

If that were allowed, this would go wrong:

```baml
global table = [[1]];

function reset() -> void {
  borrow mut t = table;           // error: `table` is only a look
  t = [];
}

borrow row = table[0];
reset();                          // nothing here says it touches `table`
print(row);
```

**You want to give one away, or drop it.** **Not possible.** Everyone else still counts on it.

```baml
global table = [1, 2];
own mine = table;                 // error: `table` is borrowed, not owned
own copy = table.clone();         // ok
```

**You want to make one inside a function.** **Not possible.** It has to be there before anything runs. It goes at the top of a file. A plain `own` can't go there, because no block would ever end it.

**You want its `drop` to run.** **Not possible.** Nothing drops a `global`, even when the program ends. If it holds something that must be flushed, do that in `main`.

---

## 10. What needs all of the above

### 10.1 Unions, `unknown` and generics

**You want `unknown` or a type parameter to hold anything.** It can. Ownership is on the binding, so a `T` is never secretly a borrow.

**You want to pass an `int[]` where a function takes `mut prices: (int | string)[]`.** **Not possible.** It could push a string into your list. A `mut` borrow needs the exact type. A look or an `own` accepts a narrower one. `Mutex` and channel types always need the exact type, since even a look at one can put something in. So does any class with one inside.

**You want to check a field and then use it.** `cart.kind is A && cart.kind.x` can narrow safely. Nobody else can change `cart` between the two.

### 10.2 Functions you only know while running

**You want to hold any function at all.** That is an `AnyFunction`. You can pass it around, store it and read its signature, but you can't call it. First `match` it, to find out which of the three kinds it is.

```baml
function use(own f: AnyFunction) -> void {
  match (f) {
    borrow g: SharedFunction => { g(); g(); },
    borrow mut g: MutFunction => { g(); g(); },
    own g: OnceFunction => { g(); }
  }
}

function hurry(f: AnyFunction) -> void {
  f();                            // error: `match` it first
}
```

| Type | To call it, you need |
| --- | --- |
| `SharedFunction` | a look |
| `MutFunction` | `borrow mut`, or to own it |
| `OnceFunction` | to own it. The call uses it up |

Every function is exactly one of the three, and none stands in for another. All three fit `AnyFunction`.

A function with a full type also fits `AnyFunction`, and the one of `SharedFunction`, `MutFunction` and `OnceFunction` that says who may call it. None of those four fits a full type by itself. `match` it.

**You want to call a function you only know while running.** Once you know its kind, call it like any other. The marks you write are sent along with the values.

```baml
function run(f: SharedFunction, mut cart: Cart) -> void {
  f(mut cart, 3);                 // throws if `f` doesn't take a `mut Cart` and an `int`
  print(cart);
}
```

Here the compiler checks your side: that you may lend `cart` for change, that nothing else is using it, and that something you gave with `own` is gone afterwards, even if the call is refused. The runtime checks the other side before the function starts: the number of arguments, their names, types and marks.

- An argument may offer more than the function needs: `own` fits where `mut` or a look is asked for, and `mut` fits a look. It may never offer less.
- A `mut` argument needs the exact type. A new value with no name counts as `own`, unless it is made of borrows.
- A function with a `lends` clause is refused, since nothing here could say what the result borrows. `match` it on its full type instead.
- Nothing in the program can hold this list of arguments. It would be a list of borrows.

**You want to call it with values from a map.** Give the map away.

```baml
function run_tool(f: SharedFunction, own args: map<string, unknown>) -> void {
  own result = f.call_dynamic(own args);
  print(result);
  print(args);                    // error: `args` was given away
}
```

`own` parameters take their value out of the map. The others borrow theirs from it, and what is left goes away after the call. So a change made through a `mut` parameter is lost. Use a normal call to keep it. `allow_coercion: true` turns an `int` into a `float` and so on, which is safe because nobody else has the values.

**You want to pass a lending function as a value.** Its type keeps the clause, as in `(mut r: Cart, int) -> Item lends mut { mut r.items }`. A type without the clause doesn't accept it.

### 10.3 Reflection

**You want to read a field by its name.** Reflection follows the same rules as the code it stands in for. `value.get<T>("name")` lends the field. Its signature is `get<T>(self, name: string) -> T lends { self }`: all of `value` stays borrowed, because the field is only known while running. A `Field` is plain information and doesn't point back at an object: write `value.get<T>(field.name)`.

**You want to read a `global` by its name.** `get_global` lends a look.

**You want to build an object by name.** `reflect.Class.instantiate` takes `own fields`. An owned map can't hold borrows, so this can't build a view, with or without a `drop`.

### 10.4 The host language

**You want to call a function from the host language.** The host can't be held to these rules. An exported function takes bare or `own` parameters and returns owned values. It has no `mut` parameters and no `lends`. A bare parameter crosses as a copy, or as a handle that dies when the call returns.

---

## 11. Reference

### 11.1 Every compiler error

| You tried to | Instead |
| --- | --- |
| use a value after giving it away | borrow it, or `.clone()` |
| fill a name whose value was given away | declare a new `own` |
| pass to an `own` parameter without `own` | write `own` at the call |
| give away something you only borrowed | ask for `own` in the signature |
| give away a `last self` | clone what you want to keep |
| write `last` outside the `drop` of `baml.Drop` | write `own self` |
| change something through a look | ask for `mut` |
| change a field not marked `mut` | mark it, or replace the object |
| look at something lent for change | `drop` the borrow first |
| change, give away or drop something lent | `drop` the borrow first |
| lend one value twice in a call, once for change | clone one, or split the call |
| take a field or element out by naming it | `remove`, `take_all`, `own` with a pattern, or clone |
| borrow part of a list | borrow the whole list or single elements, or take it apart with `own` |
| take apart, or spread, a class with a `drop` | borrow its parts |
| build an object from borrows when its class has a `drop` | give it the parts, clone them, or use a function with a `defer` that lends a view |
| keep a part of a new value past its name | name the value outside the block, or `own` it |
| own an object made of borrows | build it under `borrow` |
| put a borrow in a list under `borrow mut` | write `own`, or clone it |
| fill a `mut` field from a look, under `borrow mut` | pass it as `mut` |
| store a borrow in an owned object or list | store an index, or clone |
| return a borrow | use `lend` |
| lend something not in the clause | add it to the clause |
| lend a changeable result from a look | borrow it as `mut` |
| change a source the clause only looks at | write `mut` in the clause |
| keep something that was lent to you | `.clone()`, or have the function return it |
| keep a piece of something that has no name | name it first |
| give away or drop what a `defer` uses | clone, or do it inside the `defer` |
| touch something in a `defer` that the clause doesn't list | add it to the clause |
| `lend` while holding another loan | `drop` it first, or list what it holds |
| let a borrow leave its source's block | declare the source further out |
| add to a list while looping over it | collect, then add |
| give away an outer value inside a loop | change it in place |
| own a closure that borrows | name it with `borrow`, or capture with `own` |
| change a name a closure doesn't list | list it as `\|mut x\|` |
| pass a changing closure where a looking one is asked for | ask for `mut` in the type, or use a `Mutex` |
| clone something that isn't `Clone` | add `implements Clone {}`, ask for `T extends Clone`, or `match` on it. For a closure, write a second one. For a future, clone the result |
| `await` one future twice | own the result, then borrow it |
| `spawn` with no `scope` in the function | add one, or `global_spawn` |
| touch what a task is using | wait for the scope to end |
| change one thing from two tasks | use a `Mutex` |
| borrow a scope's local in a task | give it with `own` |
| borrow in a background task | give it `own` values, or use a `global` |
| change, give away or drop a `global` | clone it, or put a `Mutex` in it |

### 11.2 What is not possible

| Not possible | Why | More |
| --- | --- | --- |
| Two owners of one value | nobody could say when it ends | [3.1](#31-one-owner) |
| Fill a dead name again | cleanup could meet it empty | [3.1](#31-one-owner) |
| Take a value out through a borrow, or a field out of an object | it would leave a hole | [3.2](#32-looking-borrow) |
| Give away something that is borrowed | the borrow would point at nothing | [3.2](#32-looking-borrow) |
| Change something others are looking at | they would see it move | [3.3](#33-changing-borrow-mut) |
| Change two elements of one list by index | the compiler can't tell `i` from `j` | [3.3](#33-changing-borrow-mut) |
| Drop something that is lent | the borrow would point at nothing | [3.4](#34-finishing-early-drop-x) |
| Change something you may only look at | the owner was promised a look | [3.5](#35-passing-to-a-function) |
| Pass one value twice, once for change | the function would see one change while it makes the other | [3.5](#35-passing-to-a-function) |
| Take a borrow out of the block its source lives in | the source ends at the `}` | [3.6](#36-how-long-things-live) |
| Keep a part of a new value past its name | the value ends with the name | [3.6](#36-how-long-things-live) |
| Replace an object while a part is borrowed | replacing it changes every part | [3.6](#36-how-long-things-live) |
| Point a borrow at something else | its sources would be unclear | [3.6](#36-how-long-things-live) |
| Throw a borrow | the error leaves every block | [3.6](#36-how-long-things-live) |
| Thaw a frozen field | someone relied on it | [3.7](#37-what-a-class-says-about-itself) |
| Own a view, or keep a borrow in an owned object or list | it could outlive its source | [3.8](#38-objects-and-lists-made-of-borrows) |
| Fill a `mut` field from a look, under `borrow mut` | the view could change it | [3.8](#38-objects-and-lists-made-of-borrows) |
| Lend one value to two fields for change | two names could change it | [3.8](#38-objects-and-lists-made-of-borrows) |
| Add a borrow to a list | `remove` could hand it out as owned | [3.8](#38-objects-and-lists-made-of-borrows) |
| Swap a value out through a `borrow mut` | it could be a view, and then two owners share a list | [3.10](#310-emptying-a-list-a-map-or-bytes) |
| Add to the list you are looping over | the loop is looking at it | [3.11](#311-loops) |
| Give an outer value away inside a loop | it would be gone on the next pass | [3.11](#311-loops) |
| Replace a value while a `match` arm has a case of it | the case could stop being true | [3.12](#312-match-and-leaving-early) |
| Clone something that isn't `Clone` | two copies may not make sense | [3.13](#313-clone) |
| Give away or drop what a `defer` needs | the `defer` still has to run | [3.14](#314-cleaning-up-with-defer) |
| Build an object with a `drop` from borrows | its `drop` could change what isn't its own | [3.15](#315-a-class-with-a-drop) |
| Take apart an object with a `drop` | its `drop` needs all of it | [3.15](#315-a-class-with-a-drop) |
| Give `self` away inside `drop` | it would outlive its own cleanup | [3.15](#315-a-class-with-a-drop) |
| Return a borrow without `lend` | returning gives it away | [4.1](#41-lending-a-piece-of-an-argument) |
| Change a loan through a plain `borrow` | you only asked to look | [4.1](#41-lending-a-piece-of-an-argument) |
| Lend a frozen field for change | the field is frozen for everyone | [4.1](#41-lending-a-piece-of-an-argument) |
| Lend from a block | `lend` ends the function | [4.3](#43-lending-something-you-made) |
| Keep a piece of something without a name | the name is what keeps it alive | [4.3](#43-lending-something-you-made) |
| Unlock something by asking `binding_lifetime` | every line is checked as usual | [5](#5-testing-it-with-binding_lifetime) |
| Own a closure that borrows | it is a view | [6.1](#61-making-one) |
| Clone a closure | you can't see what's inside | [6.1](#61-making-one) |
| Change the list a closure is walking | the list is lent to the call | [6.1](#61-making-one) |
| Keep changing state in a closure | what it owns is frozen | [6.1](#61-making-one) |
| Pass a changing closure as a looking one | it could be called twice at once | [6.2](#62-which-function-fits-which) |
| `spawn` without a `scope` | someone has to wait for it | [7.2](#72-working-with-tasks) |
| Touch what a task changes, or change what it looks at | it runs until the scope ends | [7.2](#72-working-with-tasks) |
| Lend a task something made in its scope | it ends before the scope is done waiting | [7.2](#72-working-with-tasks) |
| Clone a future | its result has one owner | [7.2](#72-working-with-tasks) |
| Lock a `Mutex` twice in one task | two borrows would reach the same box | [7.3](#73-sharing-with-a-mutex) |
| Rule out deadlocks when compiling | only running it shows who waits for whom | [7.3](#73-sharing-with-a-mutex) |
| Stop a task that never waits | it doesn't notice the cancel | [7.5](#75-when-something-goes-wrong) |
| Borrow in a background task | your function ends first | [8.2](#82-working-in-the-background) |
| Outlive the program | background work belongs to it | [8.2](#82-working-in-the-background) |
| Change, give away or drop a `global` | everyone counts on it | [9](#9-global-variables) |
| Make a `global` in a function | it has to be there before anything runs | [9](#9-global-variables) |
| Lend a narrower type for change | the other side could put in something that doesn't fit | [10.1](#101-unions-unknown-and-generics) |
| Call an `AnyFunction` | you don't know yet what the call may do to it | [10.2](#102-functions-you-only-know-while-running) |

### 11.3 What the runtime has to do

The compiler can't deliver these promises alone. This list is what the parts above assume. Today's runtime misses several of them, and we're free to change it.

1. **A scope waits** for all its tasks, also after an error or a cancel. What they borrowed goes away only after that. The scope's own names end before the wait, which is why a task can't borrow them. A value that a `lend` hands out of the scope is the exception: it stays until the caller's borrow ends ([section 4.4](#44-cleanup-after-a-loan)).
2. **Every captured value gets its own storage.** A new `own prices` never reuses the storage of an old one that a task took.
3. **`await` uses up the future.**
4. **Waiting pauses the task, never its worker.** Otherwise a program that runs fine on many workers can freeze on one.
5. **A `Mutex` belongs to one task at a time,** and an error or a cancel opens it.
6. **A cancel never interrupts a `defer`.** Every `defer` runs exactly once.
7. **The program waits for background tasks,** and only then lets go of any `global`.
8. **The runtime knows what every task is waiting for,** so it can tell stuck from slow.
9. **An error nobody awaited is reported,** never dropped.

### 11.4 How this was checked

The rules hold up in a model of the language, and none of this has run on real BAML yet.
What was tried, what was found, and what isn't covered is in `verification/README.md`, next to this file.

### 11.5 Decided

- **Cloning is asked for.** Only types that implement `Clone` have it, and `deep_copy` goes away. `unknown` and a bare `T` don't, unless a `match` finds out while running.
- **No `replace`.** It would give one list two owners.
- **A receiver is never marked at the call,** not for `mut self` and not for `own self`.
- **Taking apart needs the whole thing.** `own` with a pattern uses the value up, and a class with a `drop` can't be taken apart.
- **A class with a `drop` owns all its parts.** It can't be built from borrows, not even when its `drop` only looks.
- **When cleanup throws while an error is on its way,** the new error wins and the old one is its `cause`, as today.
- **`x.drop()` is an ordinary call.** It takes `last self`, so it uses `x` up, and the `drop` still runs once.
- **An object's own `drop` runs first,** then its fields end, in the order the class declares them.
- **A spread is its pieces, written out.**
- **Calling a function known only while running** looks like any other call, on `SharedFunction`, `MutFunction` and `OnceFunction`. `AnyFunction` is any of the three, and has to be matched before it can be called. `reflect.call_any` goes away, and `call_dynamic` takes a map it uses up.
- **`binding_lifetime x`** says what you may do with `x` on that line.
- **Words.** `own`, `borrow`, `lend`, `drop`. `baml.Cleanup` becomes `baml.Drop`, and its function takes `last self`.
- **`mut` on the clause,** not on the return type.
- **A dead name stays dead,** and a `defer` holds the names it uses.
- **`await` uses up the future.**
- **`spawn` needs a `scope`.** Background work belongs to the process scope, through `global_spawn`.
- **One word for what the program owns: `global`.** It never goes away, and it may hold a `Mutex`.
- **Stuck tasks are cancelled,** but only when we can prove they're stuck.
- **No borrowed slices.** A range of a list can't be borrowed, only its elements. That would need a type for slices.
- **Ending borrows early.** No. Every borrow lasts to `drop` or the end of the block, whether it is direct or lent by a function. Ending all of them after the last use would run cleanup early, so a lock you take but never mention again would open straight away. Direct borrows have no cleanup, so ending only those early can be added later without changing what any working program does.
- **A `defer` that throws after a loan.** Allowed. The error surfaces in the caller, on the line where the borrow ends: at `drop`, or at the closing `}` by default. To catch it, put the borrow in a block and catch on the block: `{ borrow x = f(); … } catch (e) { … }`.
- **A condition on a `match` arm only looks** at what the arm owns, because the next arm may still need it.
- **Showing that a loan has cleanup.** No. The signature lists what is locked, and doesn't say that code runs when the borrow ends.

### 11.6 Still open

These came up while writing the rules down. Each has an answer in this doc so that nothing is left hanging, but nobody has signed off on it yet.

1. **Closures can't be cloned.** The alternative is for the type to say what a closure holds.
2. **Keeping a piece needs a name.** `zip(a, b).first` could keep the whole loan open by itself. Naming it is stricter, and can be relaxed later.
3. **A failing task doesn't cancel the others right away.** They stop when the error leaves the scope. Cancelling at once would finish sooner.
4. **What a `global` does at the start and the end.** Here they're made before `main`, and their `drop` never runs. The order they're made in isn't settled.
5. **Whether a host app embedding BAML** should get the exit messages and the wait, or handle both itself.
6. **`own` inside literals.** `Cart { items: [item] }` takes `item` without a mark, while a call needs one. Requiring `[own item]` would be consistent, and noisier.
7. **Working out the `lends` clause.** Possible for private functions. Public ones should keep it, or editing a body could break callers.
8. **Borrowed `mut` fields.** They need a pointer to a slot at run time, and so does `borrow mut curr` on an `int`. The cheaper option is to ban them, which loses views like `Writer`.
9. **Host handles.** Copy a bare parameter, or pass a handle that expires.
10. **`implements Clone {}` with nothing inside.** Here the compiler writes the body. The alternative is that everyone writes it out.
11. **What `clone()` gives back after a `match`.** Today's compiler says `Clone`, so you have to `match` again to get your `T` back. The pattern should remember that it is also a `T`.
12. **Walking a linked list in a loop.** Recursion works today. A `for` that borrows again for each step also held up in the model, but isn't part of these rules:
    `for (borrow node = list; node != null; borrow node = node.next) { ... }`
13. **Taking an optional field out.** There is no `take_all` for a `Future?` or a `Log?`. A list of one, with `pop`, works.
14. **A method as a value that lends from its object.** `own f = cart.item` has no `self` in its type any more, so a `lends { self.items }` has nothing to name. This would be an error that says to call the method, or to write a closure.
