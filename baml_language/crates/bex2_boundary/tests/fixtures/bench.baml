// The benchmark program of examples/bench_host.rs, with the same types as
// the old library's benchmark, so the numbers compare.

class Address {
    street: string,
    zip: int,
}

class Person {
    name: string,
    age: int,
    tags: string[],
    address: Address,
    nick: string?,
}

function echo_int(x: int) -> int throws never { x }

function birthday(p: Person) -> Person throws never {
    Person { name: p.name, age: p.age + 1, tags: p.tags, address: p.address, nick: p.nick }
}

function nap(ms: int) -> int {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
    ms
}

function apply(f: (int) -> int, x: int) -> int { f(x) }
