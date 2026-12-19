class Seed {
    state: int,
}

class Draw {
    value: int,
    next: Seed,
}

class Rolled<T> {
    value: T,
    next: Seed,
}

class SeedPair {
    left: Seed,
    right: Seed,
}

function mask32() -> int throws never {
    4294967295
}

function seed_from(state: int) -> Seed throws never {
    Seed {
        state: normalise(mix32(state & mask32())),
    }
}

function normalise(state: int) -> int throws never {
    let s = state & mask32();
    if (s == 0) {
        1
    } else {
        s
    }
}

function next(seed: Seed) -> Draw throws never {
    let s0 = normalise(seed.state);
    let s1 = (s0 ^ (s0 << 13)) & mask32();
    let s2 = (s1 ^ (s1 >> 17)) & mask32();
    let s3 = (s2 ^ (s2 << 5)) & mask32();
    Draw {
        value: s3,
        next: Seed { state: s3 },
    }
}

function below(seed: Seed, n: int) -> Draw throws never {
    if (n <= 0) {
        throw baml.panics.Unreachable {
            message: `below() needs a positive bound, got ${n}`,
        };
    }
    let d = next(seed);
    Draw {
        value: d.value % n,
        next: d.next,
    }
}

function split(seed: Seed) -> SeedPair throws never {
    let d = next(seed);
    SeedPair {
        left: d.next,
        right: Seed {
            state: normalise(mix32(d.value ^ 2654435769)),
        },
    }
}

function seed_for(item_id: string, index: int) -> Seed throws never {
    let id_hash = fnv1a32(item_id.to_utf8());
    Seed {
        state: normalise(mix32(id_hash ^ mix32((index & mask32()) ^ 2654435769))),
    }
}

function pick_distinct<T>(seed: Seed, pool: T[], n: int) -> Rolled<T[]> throws never {
    let remaining = pool.slice(0, pool.length());
    let taken: T[] = [];
    let s = seed;
    while (taken.length() < n && remaining.length() > 0) {
        let d = below(s, remaining.length());
        s = d.next;
        match (remaining.remove_at(d.value)) {
            let v: T => taken.push(v),
            null => {
                throw baml.panics.Unreachable {
                    message: "remove_at inside its own bounds returned null",
                };
            },
        };
    }
    Rolled<T[]> {
        value: taken,
        next: s,
    }
}

function mul32(a: int, b: int) -> int throws never {
    let lo = a & 65535;
    let hi = a >> 16;
    (((lo * b) & mask32()) + (((hi * b) & 65535) << 16)) & mask32()
}

function mix32(h: int) -> int throws never {
    let h0 = h & mask32();
    let h1 = h0 ^ (h0 >> 16);
    let h2 = mul32(h1, 2246822507);
    let h3 = h2 ^ (h2 >> 13);
    let h4 = mul32(h3, 3266489909);
    h4 ^ (h4 >> 16)
}

function fnv1a32(bytes: uint8array) -> int throws never {
    bytes
        .to_array()
        .reduce((h, b) -> { mul32(h ^ b, 16777619) }, 2166136261)
}
