class User {
    name: string,
    age: int?,
    tags: string[],
    friend: User?,
}

class Team {
    name: string,
    members: User[],
}

class Odd {
    type: string,
    read: int,
    clone: int,
    baml: int,
    roots: int,
}

class Box<T> {
    item: T,

    rust function label(self, prefix: string) -> string
}

type Tree = int | Tree[];

class Key {
    id: int,

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            self.id == other.id
        }
        function hash(self, state: baml.hash.Hasher) -> void throws never {
            self.id.hash(state);
        }
    }
}

// Rust cannot call this, because an optional parameter is passed by its name.
type WithOptional = (x: int, more?: int) -> int throws never;

// Without directives: reads objects in place.
rust function name_length(user: User) -> int

rust function friend_name(user: User) -> string?

rust function older(a: User, b: User) -> User

rust function grown_up(users: User[]) -> User[]

rust function by_name(users: User[]) -> map<string, User>

rust function total(teams: map<string, Team>) -> int

rust function new_team(name: string, size: int) -> Team

rust function odd(odd: Odd) -> Odd

rust function sum(tree: Tree) -> int

rust function type_of(value: unknown) -> string

rust function first<T>(items: T[]) -> T?

rust function replace<T>(items: T[], item: unknown) -> T

rust function same_function(f: WithOptional) -> WithOptional

rust function json_size(data: json) -> int

rust function json_wrap(data: json) -> json

// Creates and changes objects.
//rust:allow_object_writes
rust function rename(user: User, name: string) -> string

//rust:allow_object_writes
rust function set_friend(user: User, friend: User?) -> null

//rust:allow_object_writes
rust function edit_list(numbers: int[]) -> int?

//rust:allow_object_writes
rust function edit_map(counts: map<string, int>) -> int?

//rust:allow_object_writes
rust function remove_key(counts: map<Key, int>, key: Key) -> int?

enum Mode { A B C }

implements baml.ops.Equals for Mode {
    // `A` and `C` are the same key.
    function eq(self, other: Self) -> bool throws never {
        self is Mode.B == (other is Mode.B)
    }

    function hash(self, state: baml.hash.Hasher) -> void throws never {
        1.hash(state)
    }
}

function same<T extends baml.ops.Equals>(a: T, b: T) -> bool {
    a.eq(b)
}

//rust:allow_object_writes
rust function set_mode(counts: map<Mode, int>, mode: Mode, count: int) -> null

// Unlike `Mode`, has no `Equals` of its own.
enum Size { Small Large }

rust function count_sizes(sizes: Size[]) -> map<Size, int>

//rust:allow_object_writes
rust function move_size(counts: map<Size, int>, from: Size, to: Size) -> int?

//rust:allow_object_writes
rust function make_users(count: int) -> User[]

//rust:allow_object_writes
rust function type_name<T>(value: T) -> string

function user(name: string, age: int? = null, friend: User? = null) -> User {
    User {
        name: name,
        age: age,
        tags: [],
        friend: friend,
    }
}

function add(x: int, more: int = 10) -> int {
    x + more
}

testset "reading objects" {
    test "fields" {
        assert.equal(name_length(user("Ada")), 3);
        assert.equal(friend_name(user("Ada")), null);
        assert.equal(friend_name(user("Ada", friend = user("Bob"))), "Bob")
    }
    test "gives back the same object, not a copy" {
        let ada = user("Ada", age = 30);
        let bob = user("Bob", age = 40);
        let result = older(ada, bob);
        result.name = "changed";
        assert.equal(bob.name, "changed")
    }
    test "lists and maps of objects" {
        let ada = user("Ada", age = 30);
        let kid = user("Kid", age = 3);
        let adults = grown_up([ada, kid, user("Unknown")]);
        assert.equal(adults.length(), 1);
        adults[0].tags.push("same object");
        assert.equal(ada.tags, ["same object"]);
        assert.equal(by_name([ada, kid]).get("Kid")?.age, 3);
        let team = Team {
            name: "t",
            members: [ada, kid],
        };
        assert.equal(total({ "a": team, "b": team }), 4)
    }
    test "new objects inside new objects" {
        let team = new_team("new", 2);
        assert.equal(team.name, "new");
        assert.equal(team.members.length(), 2);
        assert.equal(team.members[1].name, "member 1");
        assert.equal(team.members[1].friend?.name, "member 0")
    }
    test "fields named like Rust methods" {
        let result = odd(Odd {
            type: "t",
            read: 1,
            clone: 2,
            baml: 3,
            roots: 4,
        });
        assert.equal(result, Odd {
            type: "tt",
            read: 2,
            clone: 1,
            baml: 4,
            roots: 3,
        })
    }
    test "recursive types and unknown" {
        assert.equal(sum([1, [2, 3], [[4]]]), 10);
        assert.equal(type_of(user("Ada")), "the user Ada");
        assert.equal(type_of([1, 2]), "2 items");
        assert.equal(type_of("x"), "the text x");
        assert.equal(type_of(null), "null");
        assert.equal(type_of(1.5), "something else")
    }
    test "a function with an optional parameter" {
        let same = same_function(add);
        assert.equal(same(1), 11);
        assert.equal(same(1, more = 2), 3)
    }
    test "json" {
        assert.equal(json_size({ "errors": [1, 2, 3] }), 3);
        assert.equal(json_size([1]), 1);
        assert.equal(json_size(null), 0);
        let wrapped: json = { "n": 1, "list": [true, null, 2.5, "x"] };
        assert.equal(json_wrap(wrapped), { "wrapped": wrapped, "size": 2 })
    }
}

testset "generics" {
    test "returns the caller's type" {
        assert.equal(first([1, 2]), 1);
        assert.equal(first(["a"]), "a");
        let ada = user("Ada");
        assert.equal(first([ada])?.name, "Ada");
        let empty: int[] = [];
        assert.equal(first(empty), null)
    }
    test "as a function value" {
        assert.equal([[1, 2], [3]].map(first<int>), [1, 3])
    }
    test "a method of a generic class" {
        assert.equal(Box { item: 1 }.label("a number"), "a number: 1");
        assert.equal(Box { item: "s" }.label("text"), "text: something else")
    }
    test "the type itself" {
        assert.equal(type_name(1), "int");
        assert.equal(type_name(["a"]), "string[]")
    }
}

testset "writing objects" {
    test "fields" {
        let ada = user("Ada");
        assert.equal(rename(ada, "Grace"), "Ada");
        assert.equal(ada.name, "Grace");
        set_friend(ada, ada);
        assert.equal(ada.friend?.friend?.name, "Grace");
        set_friend(ada, null);
        assert.equal(ada.friend, null)
    }
    test "lists" {
        let numbers = [1, 2, 3];
        assert.equal(edit_list(numbers), 3);
        assert.equal(numbers, [0, 10, 2]);
        let empty: int[] = [];
        assert.equal(edit_list(empty), null);
        assert.equal(empty, [0])
    }
    test "maps" {
        let counts = { "a": 1, "b": 2 };
        assert.equal(edit_map(counts), 1);
        assert.equal(counts, { "b": 2, "new": 3 })
    }
    test "many new objects, so that the collector runs" {
        let users = make_users(5000);
        assert.equal(users.length(), 5000);
        assert.equal(users[4999].name, "user 4999");
        assert.equal(users[4999].friend?.name, "user 4998")
    }
}

testset "panics" {
    test "for a map key that Rust cannot compare" {
        let counts: map<Key, int> = {};
        counts.set(Key { id: 1 }, 1);
        let message = { remove_key(counts, Key { id: 1 }).to_string() } catch_all_panics (e) {
            let p: baml.panics.UserPanic => p.message,
            _ => "another error",
        };
        assert.is_true(message.includes(".Key` as a key of a BAML map yet"));
        assert.equal(counts.length(), 1)
    }
    test "for a map key that Rust cannot hash" {
        assert.is_true(same(Mode.A, Mode.C));
        let counts: map<Mode, int> = {};
        let message = {
            set_mode(counts, Mode.A, 1);
            "no error"
        } catch_all_panics (e) {
            let p: baml.panics.UserPanic => p.message,
            _ => "another error",
        };
        assert.is_true(message.includes(".Mode` as a key of a BAML map yet"));
        assert.equal(counts.length(), 0)
    }
    test "for a value of another type" {
        let message = { replace([1, 2], "text").to_string() } catch_all_panics (e) {
            let p: baml.panics.UserPanic => p.message,
            _ => "another error",
        };
        assert.is_true(message.includes("int"));
        assert.equal(replace([1, 2], 3), 3)
    }
}

testset "maps whose key is a plain enum" {
    test "returned" {
        let counts = count_sizes([Size.Large, Size.Small, Size.Large]);
        assert.equal(counts[Size.Large], 2);
        assert.equal(counts[Size.Small], 1);
        assert.equal(counts.length(), 2)
    }
    test "changed" {
        let counts: map<Size, int> = { Size.Small: 5 };
        assert.equal(move_size(counts, Size.Small, Size.Large), 5);
        assert.equal(counts[Size.Large], 5);
        assert.equal(counts.length(), 1);
        assert.equal(move_size(counts, Size.Small, Size.Large), null)
    }
}
