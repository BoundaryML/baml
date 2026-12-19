class Array<T> {
    //baml:trust_me_bro
    function filled(length: int, value: T) -> T[] throws never {
        `
            bb0: {
                _0 = heap.array_filled(copy _1, copy _2);
                return;
            }
        `
    }

    function generate<E>(length: int, f: (int) -> T throws E) -> T[] throws E {
        let out: T[] = [];
        let i = 0;
        while (i < length) {
            out.push(f(i));
            i += 1;
        }
        out
    }

    //baml:trust_me_bro
    function length(self) -> int throws never {
        `
            bb0: {
                _0 = len(_1);
                return;
            }
        `
    }

    //baml:trust_me_bro
    function at(self, index: int) -> T? throws never {
        `
            bb0: {
                _0 = heap.array_at(copy _1, copy _2);
                return;
            }
        `
    }

    //baml:trust_me_bro
    function push(self, item: T) -> int throws never {
        `
            bb0: {
                _0 = heap.array_push(copy _1, copy _2);
                return;
            }
        `
    }

    //baml:trust_me_bro
    function pop(self) -> T? throws never {
        `
            bb0: {
                _0 = heap.array_pop(copy _1);
                return;
            }
        `
    }

    //baml:trust_me_bro
    function remove_at(self, index: int) -> T? throws never {
        `
            bb0: {
                _0 = heap.array_remove_at(copy _1, copy _2);
                return;
            }
        `
    }

    //baml:trust_me_bro
    function concat(self, other: T[]) -> T[] throws never {
        `
            bb0: {
                _0 = heap.array_concat(copy _1, copy _2);
                return;
            }
        `
    }

    function for_each<E>(self, fn: (T) -> void throws E) -> void throws E {
        for (let x in self.slice(0, self.length())) {
            fn(x);
        }
    }

    function filter<E>(self, predicate: (T) -> bool throws E) -> T[] throws E {
        let items = self.slice(0, self.length());
        let out: T[] = [];
        let n = items.length();
        let i = 0;
        while (i < n) {
            let x = items[i];
            if (predicate(x)) {
                out.push(x);
            }
            i += 1;
        }
        out
    }

    function filter_map<U, E>(self, fn: (T) -> U? throws E) -> U[] throws E {
        let out: U[] = [];
        for (let x in self.slice(0, self.length())) {
            match (fn(x)) {
                null => {},
                let y: U => {
                    out.push(y);
                },
            }
        }
        out
    }

    //baml:trust_me_bro
    function reverse(self) -> T[] throws never {
        `
            bb0: {
                _0 = heap.array_reverse(copy _1);
                return;
            }
        `
    }

    function sort_by<E>(self, compare: (T, T) -> root.ops.Ordering throws E) -> T[] throws E {
        let n = self.length();
        if (n <= 1) {
            return self;
        }
        let source = self.slice(0, n);
        let merged: T[] = [];
        let width = 1;
        while (width < n) {
            let run_start = 0;
            while (run_start < n) {
                let middle = run_start + width;
                if (middle > n) {
                    middle = n;
                }
                let run_end = middle + width;
                if (run_end > n) {
                    run_end = n;
                }
                let left = run_start;
                let right = middle;
                while (left < middle && right < run_end) {
                    match (compare(source[left], source[right])) {
                        root.ops.Ordering.Greater => {
                            merged.push(source[right]);
                            right += 1;
                        },
                        _ => {
                            merged.push(source[left]);
                            left += 1;
                        },
                    }
                }
                while (left < middle) {
                    merged.push(source[left]);
                    left += 1;
                }
                while (right < run_end) {
                    merged.push(source[right]);
                    right += 1;
                }
                run_start = run_end;
            }
            let tmp = source;
            source = merged;
            merged = tmp;
            merged.clear();
            width *= 2;
        }
        self.clear();
        let i = 0;
        while (i < n) {
            self.push(source[i]);
            i += 1;
        }
        self
    }

    function sort_by_key<U extends root.ops.Compare, E>(self, key: (T) -> U throws E) -> T[]
        throws E
    {
        let n = self.length();
        if (n <= 1) {
            return self;
        }
        let items = self.slice(0, n);
        let decorated: (U, T)[] = [];
        for (let item in items) {
            decorated.push((key(item), item));
        }
        decorated.sort_by((a: (U, T), b: (U, T)) -> root.ops.Ordering throws never {
            a.0.cmp(b.0)
        });
        self.clear();
        for (let pair in decorated) {
            self.push(pair.1);
        }
        return self;
    }

    //baml:trust_me_bro
    function slice(self, start: int, end: int) -> T[] throws never {
        `
            bb0: {
                _0 = heap.array_slice(copy _1, copy _2, copy _3);
                return;
            }
        `
    }

    //baml:dispatches to_string
    //baml:trust_me_bro
    function join(self, separator: string) -> string throws never {
        `
            bb0: {
                _0 = do_not_use_heap_call array_join(copy _1, copy _2) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    function map<U, E>(self, f: (T) -> U throws E) -> U[] throws E {
        let items = self.slice(0, self.length());
        let out: U[] = [];
        let n = items.length();
        let i = 0;
        while (i < n) {
            out.push(f(items[i]));
            i += 1;
        }
        out
    }

    function some<E>(self, predicate: (T) -> bool throws E) -> bool throws E {
        let items = self.slice(0, self.length());
        let n = items.length();
        let i = 0;
        while (i < n) {
            if (predicate(items[i])) {
                return true;
            }
            i += 1;
        }
        false
    }

    function every<E>(self, predicate: (T) -> bool throws E) -> bool throws E {
        let items = self.slice(0, self.length());
        let n = items.length();
        let i = 0;
        while (i < n) {
            if (!predicate(items[i])) {
                return false;
            }
            i += 1;
        }
        true
    }

    function find<E>(self, predicate: (T) -> bool throws E) -> T? throws E {
        let items = self.slice(0, self.length());
        let n = items.length();
        let i = 0;
        while (i < n) {
            let x = items[i];
            if (predicate(x)) {
                return x;
            }
            i += 1;
        }
        null
    }

    function find_index<E>(self, predicate: (T) -> bool throws E) -> int? throws E {
        let items = self.slice(0, self.length());
        let n = items.length();
        let i = 0;
        while (i < n) {
            if (predicate(items[i])) {
                return i;
            }
            i += 1;
        }
        null
    }

    function find_last<E>(self, predicate: (T) -> bool throws E) -> T? throws E {
        let items = self.slice(0, self.length());
        let i = items.length() - 1;
        while (i >= 0) {
            let x = items[i];
            if (predicate(x)) {
                return x;
            }
            i -= 1;
        }
        null
    }

    function find_last_index<E>(self, predicate: (T) -> bool throws E) -> int? throws E {
        let items = self.slice(0, self.length());
        let i = items.length() - 1;
        while (i >= 0) {
            if (predicate(items[i])) {
                return i;
            }
            i -= 1;
        }
        null
    }

    function includes(self, item: T) -> bool throws never {
        for (let element in self) {
            if (element == item) {
                return true;
            }
        }
        false
    }

    function index_of(self, item: T) -> int? throws never {
        for (let (let index, let element) in self.enumerate()) {
            if (element == item) {
                return index;
            }
        }
        null
    }

    function last_index_of(self, item: T) -> int? throws never {
        let index = self.length() - 1;
        while (index >= 0) {
            if (index < self.length() && self[index] == item) {
                return index;
            }
            index -= 1;
        }
        null
    }

    function reduce<A, E>(self, reducer: (A, T) -> A throws E, initial: A) -> A throws E {
        let items = self.slice(0, self.length());
        let n = items.length();
        let acc = initial;
        let i = 0;
        while (i < n) {
            acc = reducer(acc, items[i]);
            i += 1;
        }
        acc
    }

    function flat_map<U, E>(self, f: (T) -> U[] throws E) -> U[] throws E {
        let items = self.slice(0, self.length());
        let out: U[] = [];
        let n = items.length();
        let i = 0;
        while (i < n) {
            let sub = f(items[i]);
            let m = sub.length();
            let j = 0;
            while (j < m) {
                out.push(sub[j]);
                j += 1;
            }
            i += 1;
        }
        out
    }

    //baml:trust_me_bro
    function clear(self) -> null throws never {
        `
            bb0: {
                _0 = heap.array_clear(copy _1);
                return;
            }
        `
    }

    function shift(self) -> T? throws never {
        self.remove_at(0)
    }

    function unshift(self, item: T) -> int throws never {
        self.insert(item, 0) catch (e) {
            _ => self.length(),
        }
    }

    //baml:trust_me_bro
    function insert(self, item: T, idx: int) -> int throws root.errors.InvalidArgument {
        `
            bb0: {
                _0 = do_not_use_heap_call array_insert(copy _1, copy _2, copy _3) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    //baml:trust_me_bro
    function splice(self, start: int, count: int, replace: T[]) -> null
        throws root.errors.InvalidArgument
    {
        `
            bb0: {
                _0 = do_not_use_heap_call array_splice(copy _1, copy _2, copy _3, copy _4) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }
}

class Map<K, V> {
    //baml:trust_me_bro
    function length(self) -> int throws never {
        `
            bb0: {
                _0 = len(_1);
                return;
            }
        `
    }

    //baml:dispatches hash eq
    //baml:trust_me_bro
    function has(self, key: K) -> bool throws never {
        `
            bb0: {
                _0 = do_not_use_heap_call map_has(copy _1, copy _2) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    function keys(self) -> root.iter.Iterator<Item = K, Error = never> throws never {
        self.entries().map((pair: (K, V)) -> K throws never {
            pair.0
        })
    }

    function values(self) -> root.iter.Iterator<Item = V, Error = never> throws never {
        self.entries().map((pair: (K, V)) -> V throws never {
            pair.1
        })
    }

    //baml:trust_me_bro
    function _entries(self) -> (K[], V[]) throws never {
        `
            bb0: {
                _0 = heap.map_entries(copy _1);
                return;
            }
        `
    }

    function entries(self) -> root.iter.Iterator<Item = (K, V), Error = never> throws never {
        self.iter()
    }

    //baml:trust_me_bro
    function _entry_at(self, index: int) -> (K, V)? throws never {
        `
            bb0: {
                _0 = heap.map_entry_at(copy _1, copy _2);
                return;
            }
        `
    }

    function from_entries<E>(entries: root.iter.Iterable<Item = (K, V), Error = E>) -> map<K, V>
        throws E
    {
        let result: map<K, V> = {};
        let iterator = entries.iter();
        while (true) {
            match (iterator.next()) {
                root.iter.Done => {
                    break;
                },
                let pair: (K, V) => {
                    result.set(pair.0, pair.1);
                },
            }
        }
        result
    }

    //baml:dispatches hash eq
    //baml:trust_me_bro
    function set(self, key: K, value: V) -> V? throws never {
        `
            bb0: {
                _0 = do_not_use_heap_call map_set(copy _1, copy _2, copy _3) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    //baml:dispatches hash eq
    //baml:trust_me_bro
    function get(self, key: K) -> V? throws never {
        `
            bb0: {
                _0 = do_not_use_heap_call map_get(copy _1, copy _2) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    //baml:dispatches hash eq
    //baml:trust_me_bro
    function index(self, key: K) -> V throws never {
        `
            bb0: {
                _0 = do_not_use_heap_call map_index(copy _1, copy _2) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    //baml:dispatches hash eq
    //baml:trust_me_bro
    function delete(self, key: K) -> V? throws never {
        `
            bb0: {
                _0 = do_not_use_heap_call map_delete(copy _1, copy _2) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    //baml:dispatches hash eq
    //baml:trust_me_bro
    function get_or_insert(self, key: K, default: V) -> V throws never {
        `
            bb0: {
                _0 = do_not_use_heap_call map_get_or_insert(copy _1, copy _2, copy _3) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    //baml:trust_me_bro
    function clear(self) -> null throws never {
        `
            bb0: {
                _0 = heap.map_clear(copy _1);
                return;
            }
        `
    }
}

interface Summable {
    type Sum;

    function sum(self) -> Self.Sum throws never;
}

implement Summable for int[] {
    type Sum = int;

    function sum(self) -> int throws never {
        let total = 0;
        for (let x in self) {
            total += x;
        }
        total
    }
}

implement Summable for float[] {
    type Sum = float;

    function sum(self) -> float throws never {
        let total = 0.0;
        for (let x in self) {
            total += x;
        }
        total
    }
}

interface FloatStats {
    function mean(self) -> float throws root.errors.InvalidArgument;

    function median(self) -> float throws root.errors.InvalidArgument;
}

implement FloatStats for float[] {
    function mean(self) -> float throws root.errors.InvalidArgument {
        if (self.length() == 0) {
            throw root.errors.InvalidArgument {
                message: "float[].mean: cannot take the mean of an empty array",
            };
        }
        Summable.sum(self) / self.length()
    }

    function median(self) -> float throws root.errors.InvalidArgument {
        let n = self.length();
        if (n == 0) {
            throw root.errors.InvalidArgument {
                message: "float[].median: cannot take the median of an empty array",
            };
        }
        let sorted = self.slice(0, n);
        sorted.sort_by((a: float, b: float) -> root.ops.Ordering throws never {
            a.cmp(b)
        });
        let mid = n / 2;
        if (n % 2 == 1) {
            return sorted[mid];
        }
        let a = sorted[mid - 1];
        let b = sorted[mid];
        if (a.is_infinite() || b.is_infinite() || a.is_nan() || b.is_nan()) {
            return (a + b) / 2.0;
        }
        if (a.abs() < 1e300 && b.abs() < 1e300) {
            (a + b) / 2.0
        } else {
            a / 2.0 + b / 2.0
        }
    }
}
