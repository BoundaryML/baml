// Lowering calls and binds the member the checker resolved, whatever the
// receiver is spelled like.

interface RmrSpeak {
    name: string
    function speak(self) -> string throws never
    function twice(self) -> string throws never { self.speak() + self.speak() }
}

class RmrDog {
    dog_name: string
    implements RmrSpeak {
        name as dog_name
        function speak(self) -> string throws never { "dog" }
    }
}

// A field spelled like an interface the class implements is a field: the
// method after it is called on what the field holds, not on the kennel.
class RmrKennel {
    RmrSpeak: RmrSpeak
    label: string
    implements RmrSpeak {
        name as label
        function speak(self) -> string throws never { "kennel" }
    }
}

test "a field named like its interface is read before the method is called" {
    own k = RmrKennel { RmrSpeak: RmrDog { dog_name: "Rex" }, label: "K" };
    assert.equal(k.RmrSpeak.speak(), "dog");
    assert.equal(k.RmrSpeak.twice(), "dogdog");
    assert.equal(k.RmrSpeak.name, "Rex");
    borrow f = k.RmrSpeak.speak;
    assert.equal(f(), "dog");
    assert.equal(k.speak(), "kennel")
}

// A method in the middle of a path is a value of its own.
class RmrPlain {
    function speak(self) -> string throws never { "plain" }
}

test "a method value in the middle of a path has members" {
    own p = RmrPlain {};
    assert.is_true(p.speak.to_string().length() > 0);
    own s: RmrSpeak = RmrDog { dog_name: "Rex" };
    assert.is_true(s.speak.to_string().length() > 0)
}

// Interface members of a tuple's slots and of globals.
global rmr_kennel = RmrKennel { RmrSpeak: RmrDog { dog_name: "Rex" }, label: "K" };

test "interface members after a tuple slot or a global" {
    own pair: (RmrDog, RmrSpeak) = (RmrDog { dog_name: "a" }, RmrDog { dog_name: "b" });
    assert.equal(pair.0.speak(), "dog");
    assert.equal(pair.1.speak(), "dog");
    assert.equal(pair.1.name, "b");
    borrow f = pair.1.speak;
    assert.equal(f(), "dog");
    assert.equal(rmr_kennel.RmrSpeak.speak(), "dog");
    assert.equal(rmr_kennel.RmrSpeak.name, "Rex")
}

interface NarrowedLink { mut f: int }
class NarrowedLinked { mut g: int
  mut f: int
  implements NarrowedLink { f as g } }

// Narrowed to the class, `x.f` is the class's own `f`, not the linked `g`.
function narrowed_store(mut x: NarrowedLink) -> int[] {
  if (x is NarrowedLinked) { (x).f = 9; return [x.g, x.f]; } else { return []; }
}
function narrowed_add(mut x: NarrowedLink) -> int[] {
  if (x is NarrowedLinked) { (x).f += 9; return [x.g, x.f]; } else { return []; }
}
test "a store after narrowing writes the class field it names" {
  own a: NarrowedLink = NarrowedLinked { g: 1, f: 2 };
  own b: NarrowedLink = NarrowedLinked { g: 1, f: 2 };
  assert.equal(narrowed_store(mut a), [1, 9]);
  assert.equal(narrowed_add(mut b), [1, 11])
}
