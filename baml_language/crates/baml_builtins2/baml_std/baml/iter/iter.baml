class Done {}

interface Iterable {
    type Item;
    type Error = never;

    function iter(self) -> Iterator<Item = Self.Item, Error = Self.Error> throws never;

    function enumerate(self) -> Iterator<Item = (int, Self.Item), Error = Self.Error> throws never {
        Enumerate<Self.Item, Self.Error> {
            source: self.iter(),
            index: 0,
        }
    }

    function zip<U, E2>(
        self,
        other: Iterable<Item = U, Error = E2>,
    ) -> Iterator<Item = (Self.Item, U), Error = Self.Error | E2> throws never {
        Zip<Self.Item, U, Self.Error, E2> {
            left: self.iter(),
            right: other.iter(),
            pending: Done {},
            done: false,
        }
    }
}

interface Iterator requires Iterable<Item = Self.Item, Error = Self.Error> {
    type Item;
    type Error = never;

    function next(self) -> Self.Item | Done throws Self.Error;

    function map<R, E2>(
        self,
        fn: (Self.Item) -> R throws E2,
    ) -> Iterator<Item = R, Error = Self.Error | E2> throws never {
        Map<Self.Item, R, Self.Error, E2> {
            source: self,
            func: fn,
        }
    }

    function filter<E2>(
        self,
        predicate: (Self.Item) -> bool throws E2,
    ) -> Iterator<Item = Self.Item, Error = Self.Error | E2> throws never {
        Filter<Self.Item, Self.Error, E2> {
            source: self,
            predicate: predicate,
        }
    }

    function filter_map<R, E2>(
        self,
        fn: (Self.Item) -> R? throws E2,
    ) -> Iterator<Item = R, Error = Self.Error | E2> throws never {
        FilterMap<Self.Item, R, Self.Error, E2> {
            source: self,
            func: fn,
        }
    }

    function flat_map<R, E2, E3>(
        self,
        fn: (Self.Item) -> Iterable<Item = R, Error = E3> throws E2,
    ) -> Iterator<Item = R, Error = Self.Error | E2 | E3> throws never {
        FlatMap<Self.Item, R, Self.Error, E2, E3> {
            source: self,
            func: fn,
            inner: Done {},
        }
    }

    function step_by(self, n: int) -> Iterator<Item = Self.Item, Error = Self.Error> throws never {
        StepBy<Self.Item, Self.Error> {
            source: self,
            n: n,
            first: true,
        }
    }

    function chain<E2>(
        self,
        other: Iterable<Item = Self.Item, Error = E2>,
    ) -> Iterator<Item = Self.Item, Error = Self.Error | E2> throws never {
        Chain<Self.Item, Self.Error, E2> {
            first: self,
            other: other.iter(),
            first_done: false,
        }
    }

    function peekable(self) -> Peekable<Self.Item, Self.Error> throws never {
        Peekable<Self.Item, Self.Error> {
            source: self,
            buffer: Done {},
            has_buffer: false,
        }
    }

    function take(self, n: int) -> Iterator<Item = Self.Item, Error = Self.Error> throws never {
        Take<Self.Item, Self.Error> {
            source: self,
            remaining: n,
        }
    }

    function skip(self, n: int) -> Iterator<Item = Self.Item, Error = Self.Error> throws never {
        Skip<Self.Item, Self.Error> {
            source: self,
            remaining: n,
        }
    }

    function take_while<E2>(
        self,
        predicate: (Self.Item) -> bool throws E2,
    ) -> Iterator<Item = Self.Item, Error = Self.Error | E2> throws never {
        TakeWhile<Self.Item, Self.Error, E2> {
            source: self,
            predicate: predicate,
            done: false,
        }
    }

    function skip_while<E2>(
        self,
        predicate: (Self.Item) -> bool throws E2,
    ) -> Iterator<Item = Self.Item, Error = Self.Error | E2> throws never {
        SkipWhile<Self.Item, Self.Error, E2> {
            source: self,
            predicate: predicate,
            skipping: true,
        }
    }

    function collect(self) -> Self.Item[] throws Self.Error {
        let r: Self.Item[] = [];
        while (true) {
            match (self.next()) {
                Done => {
                    break;
                },
                let x: Self.Item => r.push(x),
            }
        }
        r
    }

    function partition<E2>(
        self,
        predicate: (Self.Item) -> bool throws E2,
    ) -> (Self.Item[], Self.Item[]) throws Self.Error | E2 {
        let accepted: Self.Item[] = [];
        let rejected: Self.Item[] = [];
        while (true) {
            match (self.next()) {
                Done => {
                    break;
                },
                let item: Self.Item => {
                    if (predicate(item)) {
                        accepted.push(item);
                    } else {
                        rejected.push(item);
                    }
                },
            }
        }
        (accepted, rejected)
    }

    function reduce<A, E2>(self, fn: (A, Self.Item) -> A throws E2, initial: A) -> A
        throws Self.Error | E2
    {
        let acc: A = initial;
        while (true) {
            match (self.next()) {
                Done => {
                    break;
                },
                let x: Self.Item => {
                    acc = fn(acc, x);
                },
            }
        }
        acc
    }

    function count(self) -> int throws Self.Error {
        let n: int = 0;
        while (true) {
            match (self.next()) {
                Done => {
                    break;
                },
                let x: Self.Item => {
                    n += 1;
                },
            }
        }
        n
    }

    function for_each<E2>(self, fn: (Self.Item) -> void throws E2) -> void throws Self.Error | E2 {
        while (true) {
            match (self.next()) {
                Done => {
                    break;
                },
                let x: Self.Item => {
                    fn(x);
                },
            }
        }
    }

    function some<E2>(self, predicate: (Self.Item) -> bool throws E2) -> bool
        throws Self.Error | E2
    {
        while (true) {
            match (self.next()) {
                Done => {
                    break;
                },
                let x: Self.Item => {
                    if (predicate(x)) {
                        return true;
                    }
                },
            }
        }
        false
    }

    function every<E2>(self, predicate: (Self.Item) -> bool throws E2) -> bool
        throws Self.Error | E2
    {
        while (true) {
            match (self.next()) {
                Done => {
                    break;
                },
                let x: Self.Item => {
                    if (!predicate(x)) {
                        return false;
                    }
                },
            }
        }
        true
    }

    function find<E2>(self, predicate: (Self.Item) -> bool throws E2) -> Self.Item?
        throws Self.Error | E2
    {
        while (true) {
            match (self.next()) {
                Done => {
                    break;
                },
                let x: Self.Item => {
                    if (predicate(x)) {
                        return x;
                    }
                },
            }
        }
        null
    }
}

function flatten<R, E, E3, I extends Iterable<Item = R, Error = E3>>(
    src: Iterator<Item = I, Error = E>,
) -> Iterator<Item = R, Error = E | E3> throws never {
    Flatten<I, R, E, E3> {
        source: src,
        inner: Done {},
    }
}

function unzip<A, B, E>(source: Iterable<Item = (A, B), Error = E>) -> (A[], B[]) throws E {
    let left: A[] = [];
    let right: B[] = [];
    let iterator = source.iter();
    while (true) {
        match (iterator.next()) {
            Done => {
                break;
            },
            let pair: (A, B) => {
                left.push(pair.0);
                right.push(pair.1);
            },
        }
    }
    (left, right)
}

class Enumerate<T, E> {
    source: Iterator<Item = T, Error = E>,
    index: int,

    implements Iterable {
        type Item = (int, T);
        type Error = E;
        function iter(self) -> Iterator<Item = (int, T), Error = E> throws never {
            self
        }
    }
    implements Iterator {
        type Item = (int, T);
        type Error = E;
        function next(self) -> (int, T) | Done throws E {
            match (self.source.next()) {
                Done => Done {},
                let value: T => {
                    let pair: (int, T) = (self.index, value);
                    self.index += 1;
                    pair
                },
            }
        }
    }
}

class Zip<T, U, E, E2> {
    left: Iterator<Item = T, Error = E>,
    right: Iterator<Item = U, Error = E2>,
    pending: T | Done,
    done: bool,

    implements Iterable {
        type Item = (T, U);
        type Error = E | E2;
        function iter(self) -> Iterator<Item = (T, U), Error = E | E2> throws never {
            self
        }
    }
    implements Iterator {
        type Item = (T, U);
        type Error = E | E2;
        function next(self) -> (T, U) | Done throws E | E2 {
            if (self.done) {
                return Done {};
            }
            if (self.pending is Done) {
                self.pending = self.left.next();
                if (self.pending is Done) {
                    self.done = true;
                    return Done {};
                }
            }
            match (self.right.next()) {
                Done => {
                    self.done = true;
                    self.pending = Done {};
                    Done {}
                },
                let right: U => {
                    let left: T = self.pending else {
                        return Done {};
                    };
                    self.pending = Done {};
                    (left, right)
                },
            }
        }
    }
}

class ArrayIterator<T> {
    arr: T[],
    idx: int,

    function new(arr: T[]) -> ArrayIterator<T> throws never {
        ArrayIterator<T> { arr: arr, idx: 0 }
    }

    implements Iterable {
        type Item = T;
        type Error = never;

        function iter(self) -> Iterator<Item = T, Error = never> throws never {
            self
        }
    }

    implements Iterator {
        type Item = T;
        type Error = never;

        function next(self) -> T | Done throws never {
            if (self.idx >= self.arr.length()) {
                return Done {};
            }
            let item = self.arr[self.idx];
            self.idx += 1;
            return item;
        }
    }
}

class MapIterator<K, V> {
    source: map<K, V>,
    index: int,

    implements Iterable {
        type Item = (K, V);
        type Error = never;
        function iter(self) -> Iterator<Item = (K, V), Error = never> throws never {
            self
        }
    }

    implements Iterator {
        type Item = (K, V);
        type Error = never;
        function next(self) -> (K, V) | Done throws never {
            match (self.source._entry_at(self.index)) {
                null => Done {},
                let pair => {
                    self.index += 1;
                    pair
                },
            }
        }
    }
}

class Range {
    i: int,
    max: int,
    step: int,

    function new(min: int, max: int, step: int = 1) -> Range throws never {
        Range {
            i: min,
            max: max,
            step: step,
        }
    }

    implements Iterable {
        type Item = int;
        type Error = never;

        function iter(self) -> Iterator<Item = int, Error = never> throws never {
            self
        }
    }

    implements Iterator {
        type Item = int;
        type Error = never;

        function next(self) -> int | Done throws never {
            if (self.i < self.max) {
                let cur = self.i;
                if (self.step > 0 && cur > int.max_value() - self.step) {
                    self.i = self.max;
                } else {
                    self.i = cur + self.step;
                }
                cur
            } else {
                Done {}
            }
        }
    }
}

class Repeat<T> {
    value: T,
    count: int,

    function new(value: T, count: int = -1) -> Repeat<T> throws never {
        Repeat<T> {
            value: value,
            count: count,
        }
    }

    implements Iterable {
        type Item = T;
        type Error = never;

        function iter(self) -> Iterator<Item = T, Error = never> throws never {
            self
        }
    }

    implements Iterator {
        type Item = T;
        type Error = never;

        function next(self) -> T | Done throws never {
            if (self.count < 0) {
                self.value
            } else if (self.count > 0) {
                self.count -= 1;
                self.value
            } else {
                Done {}
            }
        }
    }
}

class Map<T, R, E, E2> {
    source: Iterator<Item = T, Error = E>,
    func: (T) -> R throws E2,

    implements Iterable {
        type Item = R;
        type Error = E | E2;

        function iter(self) -> Iterator<Item = R, Error = E | E2> throws never {
            self
        }
    }

    implements Iterator {
        type Item = R;
        type Error = E | E2;

        function next(self) -> R | Done throws E | E2 {
            match (self.source.next()) {
                Done => Done {},
                let x: T => (self.func)(x),
            }
        }
    }
}

class Filter<T, E, E2> {
    source: Iterator<Item = T, Error = E>,
    predicate: (T) -> bool throws E2,

    implements Iterable {
        type Item = T;
        type Error = E | E2;

        function iter(self) -> Iterator<Item = T, Error = E | E2> throws never {
            self
        }
    }

    implements Iterator {
        type Item = T;
        type Error = E | E2;

        function next(self) -> T | Done throws E | E2 {
            while (true) {
                match (self.source.next()) {
                    Done => {
                        return Done {};
                    },
                    let x: T => {
                        if ((self.predicate)(x)) {
                            return x;
                        }
                    },
                }
            }
        }
    }
}

class FilterMap<T, R, E, E2> {
    source: Iterator<Item = T, Error = E>,
    func: (T) -> R? throws E2,

    implements Iterable {
        type Item = R;
        type Error = E | E2;

        function iter(self) -> Iterator<Item = R, Error = E | E2> throws never {
            self
        }
    }

    implements Iterator {
        type Item = R;
        type Error = E | E2;

        function next(self) -> R | Done throws E | E2 {
            while (true) {
                match (self.source.next()) {
                    Done => {
                        return Done {};
                    },
                    let x: T => {
                        match ((self.func)(x)) {
                            null => {},
                            let y: R => {
                                return y;
                            },
                        }
                    },
                }
            }
        }
    }
}

class FlatMap<T, R, E, E2, E3> {
    source: Iterator<Item = T, Error = E>,
    func: (T) -> Iterable<Item = R, Error = E3> throws E2,
    inner: Iterator<Item = R, Error = E3> | Done,

    implements Iterable {
        type Item = R;
        type Error = E | E2 | E3;

        function iter(self) -> Iterator<Item = R, Error = E | E2 | E3> throws never {
            self
        }
    }

    implements Iterator {
        type Item = R;
        type Error = E | E2 | E3;

        function next(self) -> R | Done throws E | E2 | E3 {
            while (true) {
                match (self.inner) {
                    let cur: Iterator<Item = R, Error = E3> => {
                        match (cur.next()) {
                            Done => {
                                self.inner = Done {};
                            },
                            let y: R => {
                                return y;
                            },
                        }
                    },
                    Done => {
                        match (self.source.next()) {
                            Done => {
                                return Done {};
                            },
                            let x: T => {
                                let it = (self.func)(x).iter();
                                self.inner = it;
                            },
                        }
                    },
                }
            }
        }
    }
}

class Flatten<I extends Iterable<Item = R, Error = E3>, R, E, E3> {
    source: Iterator<Item = I, Error = E>,
    inner: Iterator<Item = R, Error = E3> | Done,

    implements Iterable {
        type Item = R;
        type Error = E | E3;

        function iter(self) -> Iterator<Item = R, Error = E | E3> throws never {
            self
        }
    }

    implements Iterator {
        type Item = R;
        type Error = E | E3;

        function next(self) -> R | Done throws E | E3 {
            while (true) {
                match (self.inner) {
                    let cur: Iterator<Item = R, Error = E3> => {
                        match (cur.next()) {
                            Done => {
                                self.inner = Done {};
                            },
                            let y: R => {
                                return y;
                            },
                        }
                    },
                    Done => {
                        match (self.source.next()) {
                            Done => {
                                return Done {};
                            },
                            let x: I => {
                                let it = x.iter();
                                self.inner = it;
                            },
                        }
                    },
                }
            }
        }
    }
}

class Peekable<T, E> {
    source: Iterator<Item = T, Error = E>,
    buffer: T | Done,
    has_buffer: bool,

    function peek(self) -> T | Done throws E {
        if (self.has_buffer) {
            return self.buffer;
        }
        let v = self.source.next();
        self.buffer = v;
        self.has_buffer = true;
        v
    }

    implements Iterable {
        type Item = T;
        type Error = E;

        function iter(self) -> Iterator<Item = T, Error = E> throws never {
            self
        }
    }

    implements Iterator {
        type Item = T;
        type Error = E;

        function next(self) -> T | Done throws E {
            if (self.has_buffer) {
                let v = self.buffer;
                self.buffer = Done {};
                self.has_buffer = false;
                return v;
            }
            self.source.next()
        }
    }
}

class StepBy<T, E> {
    source: Iterator<Item = T, Error = E>,
    n: int,
    first: bool,

    implements Iterable {
        type Item = T;
        type Error = E;

        function iter(self) -> Iterator<Item = T, Error = E> throws never {
            self
        }
    }

    implements Iterator {
        type Item = T;
        type Error = E;

        function next(self) -> T | Done throws E {
            if (self.first) {
                self.first = false;
                return self.source.next();
            }
            for (let i = 0; i < self.n - 1; i += 1) {
                match (self.source.next()) {
                    Done => {
                        return Done {};
                    },
                    let x: T => {},
                }
            }
            self.source.next()
        }
    }
}

class Chain<T, E, E2> {
    first: Iterator<Item = T, Error = E>,
    other: Iterator<Item = T, Error = E2>,
    first_done: bool,

    implements Iterable {
        type Item = T;
        type Error = E | E2;

        function iter(self) -> Iterator<Item = T, Error = E | E2> throws never {
            self
        }
    }

    implements Iterator {
        type Item = T;
        type Error = E | E2;

        function next(self) -> T | Done throws E | E2 {
            if (!self.first_done) {
                match (self.first.next()) {
                    Done => {
                        self.first_done = true;
                    },
                    let x: T => {
                        return x;
                    },
                }
            }
            self.other.next()
        }
    }
}

class Take<T, E> {
    source: Iterator<Item = T, Error = E>,
    remaining: int,

    implements Iterable {
        type Item = T;
        type Error = E;

        function iter(self) -> Iterator<Item = T, Error = E> throws never {
            self
        }
    }

    implements Iterator {
        type Item = T;
        type Error = E;

        function next(self) -> T | Done throws E {
            if (self.remaining <= 0) {
                return Done {};
            }
            match (self.source.next()) {
                Done => {
                    self.remaining = 0;
                },
                let x: T => {
                    self.remaining -= 1;
                    return x;
                },
            }
            Done {}
        }
    }
}

class Skip<T, E> {
    source: Iterator<Item = T, Error = E>,
    remaining: int,

    implements Iterable {
        type Item = T;
        type Error = E;

        function iter(self) -> Iterator<Item = T, Error = E> throws never {
            self
        }
    }

    implements Iterator {
        type Item = T;
        type Error = E;

        function next(self) -> T | Done throws E {
            while (self.remaining > 0) {
                match (self.source.next()) {
                    Done => {
                        self.remaining = 0;
                        return Done {};
                    },
                    let x: T => {
                        self.remaining -= 1;
                    },
                }
            }
            self.source.next()
        }
    }
}

class TakeWhile<T, E, E2> {
    source: Iterator<Item = T, Error = E>,
    predicate: (T) -> bool throws E2,
    done: bool,

    implements Iterable {
        type Item = T;
        type Error = E | E2;

        function iter(self) -> Iterator<Item = T, Error = E | E2> throws never {
            self
        }
    }

    implements Iterator {
        type Item = T;
        type Error = E | E2;

        function next(self) -> T | Done throws E | E2 {
            if (self.done) {
                return Done {};
            }
            match (self.source.next()) {
                Done => {
                    self.done = true;
                },
                let x: T => {
                    if ((self.predicate)(x)) {
                        return x;
                    }
                    self.done = true;
                },
            }
            Done {}
        }
    }
}

class SkipWhile<T, E, E2> {
    source: Iterator<Item = T, Error = E>,
    predicate: (T) -> bool throws E2,
    skipping: bool,

    implements Iterable {
        type Item = T;
        type Error = E | E2;

        function iter(self) -> Iterator<Item = T, Error = E | E2> throws never {
            self
        }
    }

    implements Iterator {
        type Item = T;
        type Error = E | E2;

        function next(self) -> T | Done throws E | E2 {
            while (self.skipping) {
                match (self.source.next()) {
                    Done => {
                        self.skipping = false;
                        return Done {};
                    },
                    let x: T => {
                        if (!(self.predicate)(x)) {
                            self.skipping = false;
                            return x;
                        }
                    },
                }
            }
            self.source.next()
        }
    }
}

implement<T> Iterable for T[] {
    type Item = T;
    type Error = never;

    function iter(self) -> Iterator<Item = T, Error = never> throws never {
        ArrayIterator.new(self)
    }
}

implement<K, V> Iterable for map<K, V> {
    type Item = (K, V);
    type Error = never;

    function iter(self) -> Iterator<Item = (K, V), Error = never> throws never {
        MapIterator<K, V> {
            source: self,
            index: 0,
        }
    }
}

implement Iterable for string {
    type Item = string;
    type Error = never;

    function iter(self) -> Iterator<Item = string, Error = never> throws never {
        self.chars().iter()
    }
}
