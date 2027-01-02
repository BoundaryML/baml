/// An ordered, growable sequence of `T`.
///
/// `Array<T>` and the `T[]` shorthand are the same type. Values come from an
/// array literal (`[1, 2, 3]`) or from the `baml.Array.filled` / `baml.Array.generate`
/// constructors below.
///
/// Arrays are heap objects with reference semantics: binding one to a second
/// name, passing it to a function, or storing it inside another container
/// shares the one array, so every mutating method (`push`, `pop`, `sort_by`,
/// `clear`, …) is visible through every reference to it. The methods that
/// return a `T[]` instead — `concat`, `slice`, `reverse`, `map`, `filter`, … —
/// build a fresh array, but they copy only one level deep: the elements are the
/// same values, so a nested array, map, or class instance stays shared.
///
/// `arr[i]` reads and `arr[i] = v` writes through the array. Both accept a
/// negative index, counting back from the end (`-1` is the last element), and
/// both raise `baml.panics.IndexOutOfBounds` for an index that still lands
/// outside the array; `at` is the non-panicking read. Where JavaScript answers
/// a failed lookup or search with `undefined` or `-1`, the methods here answer
/// `null`.
///
/// Every method that takes a callback walks a snapshot of the array taken
/// before the first call, so a callback may mutate `self` without changing
/// which elements are visited. An error thrown by a callback propagates
/// immediately, stopping the walk and discarding any partial result.
class Array<T> {
    /// Returns an array of `length` elements, every one of them `value`.
    ///
    /// The idiomatic way to allocate a runtime-sized, pre-initialized buffer —
    /// Fenwick trees, DP tables, adjacency lists — without a `while`/`push`
    /// loop.
    ///
    /// Every slot holds that one `value`, so for a reference type all slots
    /// alias the same object and mutating one slot mutates them all. Use
    /// `baml.Array.generate` for an independent value per slot.
    ///
    /// # Parameters
    /// - `length`: how many elements to create. Zero or negative produces an
    ///   empty array.
    /// - `value`: the value stored in every slot.
    ///
    /// # Examples
    /// ```baml
    /// baml.Array.filled(3, 0)     // [0, 0, 0]
    /// baml.Array.filled(-1, 0)    // []
    ///
    /// own shared: int[] = [];
    /// own rows = baml.Array.filled(3, shared);   // every slot is `shared` itself
    /// rows[0].push(1);                      // rows is now [[1], [1], [1]]
    /// ```
    //baml:trust_me_bro
    function filled(length: int, value: T) -> T[] throws never {
        `
            bb0: {
                _0 = heap.array_filled(copy _1, copy _2);
                return;
            }
        `
    }

    /// Returns an array of `length` elements, where element `i` is `f(i)`.
    ///
    /// Unlike `baml.Array.filled`, which reuses one shared value, every slot gets an
    /// independent value — the alias-free way to build runtime-sized buffers of
    /// reference types, such as the rows of a grid. This is JavaScript's
    /// [`Array.from({ length }, f)`](https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Array/from)
    /// and a Python list comprehension.
    ///
    /// # Parameters
    /// - `length`: how many elements to create. Zero or negative produces an
    ///   empty array and never calls `f`.
    /// - `f`: called once per index `0, 1, …, length - 1`, in order, to produce
    ///   that slot's value.
    ///
    /// # Examples
    /// ```baml
    /// baml.Array.generate(3, (i: int) -> int { i * i })      // [0, 1, 4]
    /// // A 2D grid whose rows can be mutated independently:
    /// baml.Array.generate(rows, (r: int) -> int[] { baml.Array.filled(cols, 0) })
    /// ```
    function generate<E>(length: int, f: (int) -> T throws E) -> T[] throws E {
        own out: T[] = [];
        own i = 0;
        while (i < length) {
            out.push(f(i));
            i += 1;
        }
        out
    }

    /// Returns the number of elements. `O(1)` — the length is stored, not
    /// counted.
    //baml:trust_me_bro
    function length(self) -> int throws never {
        `
            bb0: {
                _0 = len(_1);
                return;
            }
        `
    }

    /// Returns `true` if the array has no elements. `O(1)`.
    ///
    /// # Examples
    /// ```baml
    /// [].is_empty()         // true
    /// [1, 2, 3].is_empty()  // false
    /// ```
    /// baml:$trace=trace.hidden
    function is_empty(self) -> bool throws never {
        self.length() == 0
    }

    /// Returns the element at `index`, or `null` if out of bounds.
    ///
    /// Resolves `index` exactly as the subscript does, negative indices
    /// included, but returns `null` where `self[index]` raises
    /// `baml.panics.IndexOutOfBounds`. This is JavaScript's
    /// [`Array.prototype.at`](https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Array/at),
    /// with `null` in place of `undefined`.
    ///
    /// When `T` is itself nullable the result is ambiguous: a stored `null` and
    /// an out-of-range index are indistinguishable. Compare `index` against
    /// `length()` when the difference matters.
    ///
    /// # Examples
    /// ```baml
    /// [10, 20, 30].at(-1)   // 30
    /// [10, 20, 30].at(99)   // null
    /// ```
    //baml:trust_me_bro
    function at(self, index: int) -> T? lends { self } throws never {
        `
            bb0: {
                _0 = heap.array_at(copy _1, copy _2);
                return;
            }
        `
    }

    /// Appends `item` to the end of the array and returns the new length.
    /// Amortized `O(1)`.
    //baml:trust_me_bro
    function push(mut self, own item: T) -> int throws never {
        `
            bb0: {
                _0 = heap.array_push(copy _1, copy _2);
                return;
            }
        `
    }

    /// Removes and returns the last element, or `null` if the array is empty.
    /// `O(1)` — the inverse of `push`.
    ///
    /// When `T` is nullable, `null` means either "the array was empty" or "the
    /// last element was `null`". Drive a drain loop off `length()` in that
    /// case.
    //baml:trust_me_bro
    function pop(mut self) -> T? throws never {
        `
            bb0: {
                _0 = heap.array_pop(copy _1);
                return;
            }
        `
    }

    /// Removes and returns the element at `index`, or `null` if out of bounds.
    ///
    /// Resolves `index` as `at` does; an out-of-range `index` leaves the array
    /// unchanged. `O(n)`, because later elements shift backward — `pop` is the
    /// `O(1)` removal from the end.
    ///
    /// # Examples
    /// ```baml
    /// own xs = [10, 20, 30];
    /// xs.remove_at(1)   // 20   xs is now [10, 30]
    /// xs.remove_at(-1)  // 30   xs is now [10]
    /// xs.remove_at(99)  // null
    /// ```
    //baml:trust_me_bro
    function remove_at(mut self, index: int) -> T? throws never {
        `
            bb0: {
                _0 = heap.array_remove_at(copy _1, copy _2);
                return;
            }
        `
    }

    /// Returns the elements of `self` followed by the elements of `other`.
    /// Neither input is mutated.
    //baml:trust_me_bro
    function concat(self, other: T[]) -> T[] throws never {
        `
            bb0: {
                _0 = heap.array_concat(copy _1, copy _2);
                return;
            }
        `
    }

    /// Calls `fn` once for each element, left to right.
    function for_each<E>(self, mut fn: mut (T) -> void throws E) -> void throws E {
        for (own x in self.slice(0, self.length())) {
            fn(x);
        }
    }

    /// Returns the elements matching `predicate`, in order.
    ///
    /// JavaScript's
    /// [`Array.prototype.filter`](https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Array/filter).
    /// For a lazy version, use `iter().filter(predicate)`.
    function filter<E>(self, predicate: (T) -> bool throws E) -> T[] throws E {
        own items = self.slice(0, self.length());
        own out: T[] = [];
        own n = items.length();
        own i = 0;
        while (i < n) {
            own x = items[i];
            if (predicate(x)) {
                out.push(x);
            }
            i += 1;
        }
        out
    }

    /// Returns the non-null results of `fn` — mapping and filtering in one
    /// pass.
    ///
    /// A `null` result drops that element, which makes a mapped-to `null`
    /// indistinguishable from a drop when `U` is itself nullable. For a lazy
    /// version, use `iter().filter_map(fn)`.
    function filter_map<U, E>(self, fn: (T) -> U? throws E) -> U[] throws E {
        own out: U[] = [];
        for (own x in self.slice(0, self.length())) {
            match (fn(x)) {
                null => {},
                own y: U => {
                    out.push(y);
                },
            }
        }
        out
    }

    /// Returns the elements in reverse order.
    ///
    /// Unlike JavaScript's `Array.prototype.reverse`, which reverses in place,
    /// this is the copying form — the equivalent is
    /// [`toReversed`](https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Array/toReversed).
    ///
    /// # Examples
    ///
    /// ```baml
    /// own arr = [1, 2, 3];
    /// own reversed = arr.reverse();
    /// assert.equal(reversed, [3, 2, 1]);
    /// ```
    //baml:trust_me_bro
    function reverse(self) -> T[] throws never {
        `
            bb0: {
                _0 = heap.array_reverse(copy _1);
                return;
            }
        `
    }

    /// Sorts the array in place using a comparator and returns `self` — the
    /// same array object, not a copy.
    ///
    /// The comparator returns a `baml.ops.Ordering`: `Less` sorts the first
    /// argument before the second, `Equal` keeps their relative order, and
    /// `Greater` sorts it after. This is the same three-way answer
    /// `baml.ops.Compare.cmp` produces, so `a.cmp(b)` is directly usable as a
    /// comparator body. The sort is stable, so elements the comparator calls
    /// `Equal` stay in their original order.
    ///
    /// Comparator calls run sequentially in a deterministic merge order, but
    /// that order is an implementation detail; a comparator must not depend on
    /// a particular comparison sequence.
    ///
    /// The write-back happens only once the whole sort completes. A comparator
    /// that throws therefore leaves `self` in its pre-sort order, and one that
    /// mutates `self` has those mutations discarded.
    ///
    /// # Examples
    ///
    /// ```baml
    /// xs.sort_by((a: int, b: int) -> baml.ops.Ordering throws never { a.cmp(b) })
    /// ```
    function sort_by<E>(mut self, compare: (T, T) -> root.ops.Ordering throws E) -> T[]
        lends mut { mut self } throws E
    {
        own n = self.length();
        if (n <= 1) {
            return self;
        }
        own source = self.slice(0, n);
        own merged: T[] = [];
        own width = 1;
        while (width < n) {
            own run_start = 0;
            while (run_start < n) {
                own middle = run_start + width;
                if (middle > n) {
                    middle = n;
                }
                own run_end = middle + width;
                if (run_end > n) {
                    run_end = n;
                }
                own left = run_start;
                own right = middle;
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
            own tmp = source;
            source = merged;
            merged = tmp;
            merged._clear();
            width *= 2;
        }
        self._clear();
        own i = 0;
        while (i < n) {
            self.push(source[i]);
            i += 1;
        }
        self
    }

    /// Sorts the array in place by a key, then returns `self` — the same array
    /// object, not a copy.
    ///
    /// Each key is computed exactly once, left to right, and the elements are
    /// then ordered by their keys' natural order (`baml.ops.Compare.cmp`). That
    /// compute-once guarantee is what makes this cheaper than the equivalent
    /// `sort_by` when the key is expensive to derive. The sort is stable, so
    /// elements with equal keys keep their original order.
    ///
    /// Like `sort_by`, the write-back happens only on success: a `key` that
    /// throws leaves `self` in its pre-sort order, and a `key` that mutates
    /// `self` has those mutations discarded.
    ///
    /// The key type must implement `baml.ops.Compare`, whose ordering is total
    /// and `throws never`, so the only error is the key callback's own `E`.
    function sort_by_key<U extends root.ops.Compare, E>(mut self, key: (T) -> U throws E) -> T[]
        lends mut { mut self } throws E
    {
        own n = self.length();
        if (n <= 1) {
            return self;
        }
        own items = self.slice(0, n);
        own decorated: (U, T)[] = [];
        for (own item in items) {
            decorated.push((key(item), item));
        }
        decorated.sort_by((a: (U, T), b: (U, T)) -> root.ops.Ordering throws never {
            a.0.cmp(b.0)
        });
        self._clear();
        for (own pair in decorated) {
            self.push(pair.1);
        }
        return self;
    }

    /// Returns the elements from `start` (inclusive) to `end` (exclusive).
    ///
    /// Negative bounds count from the end. Unlike `at` and the subscript, an
    /// out-of-range bound is clamped into `[0, length()]` rather than reported,
    /// and an `end` at or before `start` yields an empty array — so `slice`
    /// never fails. This is JavaScript's
    /// [`Array.prototype.slice`](https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Array/slice),
    /// with both bounds required. `slice(0, length())` is the idiomatic shallow
    /// copy.
    ///
    /// # Examples
    /// ```baml
    /// [1, 2, 3, 4].slice(1, 3)   // [2, 3]
    /// [1, 2, 3].slice(-2, 3)     // [2, 3]
    /// [1, 2, 3].slice(2, 1)      // []
    /// ```
    //baml:trust_me_bro
    function slice(self, start: int, end: int) -> T[] throws never {
        `
            bb0: {
                _0 = heap.array_slice(copy _1, copy _2, copy _3);
                return;
            }
        `
    }

    /// Joins the elements into one string, separated by `separator`.
    ///
    /// Each element is rendered with `string.from`: a runtime type implementing
    /// `baml.ToString` uses its `to_string` override, and everything else falls
    /// back to the default structural rendering. `separator` appears exactly
    /// `length() - 1` times, so an empty array joins to `""` and a one-element
    /// array to just that element's rendering.
    ///
    /// # Examples
    ///
    /// ```baml
    /// [1, 2, 3].join(",")  // "1,2,3"
    /// [true, false, true].join("||")  // "true||false||true"
    /// ```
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

    /// Applies `f` to each element and returns the results, in order.
    ///
    /// JavaScript's
    /// [`Array.prototype.map`](https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Array/map).
    /// For a lazy version, use `iter().map(f)`.
    ///
    /// # Examples
    ///
    /// ```baml
    /// [1, 2, 3].map((x: int) -> int { x * 2 })                   // [2, 4, 6]
    /// ["a", "bb", "ccc"].map((x: string) -> int { x.length() })  // [1, 2, 3]
    /// ```
    function map<U, E>(self, f: (T) -> U throws E) -> U[] throws E {
        own items = self.slice(0, self.length());
        own out: U[] = [];
        own n = items.length();
        own i = 0;
        while (i < n) {
            out.push(f(items[i]));
            i += 1;
        }
        out
    }

    /// Returns `true` if `predicate` returns true for any element.
    ///
    /// Scans left to right and short-circuits on the first true, so later
    /// elements are never passed to `predicate`. An empty array returns
    /// `false`. This is JavaScript's
    /// [`some`](https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Array/some)
    /// and Python's `any`.
    ///
    /// # Examples
    /// ```baml
    /// [1, 2, 3].some((x: int) -> bool { x > 2 })   // true
    /// [].some((x: int) -> bool { true })           // false
    /// ```
    function some<E>(self, predicate: (T) -> bool throws E) -> bool throws E {
        own items = self.slice(0, self.length());
        own n = items.length();
        own i = 0;
        while (i < n) {
            if (predicate(items[i])) {
                return true;
            }
            i += 1;
        }
        false
    }

    /// Returns `true` if `predicate` returns true for *every* element.
    ///
    /// Scans left to right and short-circuits on the first false. An empty
    /// array returns `true`. This is JavaScript's
    /// [`every`](https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Array/every)
    /// and Python's `all`.
    ///
    /// # Examples
    /// ```baml
    /// [2, 4, 6].every((x: int) -> bool { x % 2 == 0 })   // true
    /// [].every((x: int) -> bool { false })               // true
    /// ```
    function every<E>(self, predicate: (T) -> bool throws E) -> bool throws E {
        own items = self.slice(0, self.length());
        own n = items.length();
        own i = 0;
        while (i < n) {
            if (!predicate(items[i])) {
                return false;
            }
            i += 1;
        }
        true
    }

    /// Returns the first element matching `predicate`, or `null` if none does.
    ///
    /// Scans left to right and short-circuits on the first match. When `T` is
    /// nullable the result is ambiguous — a matched `null` element and "no
    /// match" look the same; use `find_index` there.
    ///
    /// # Examples
    /// ```baml
    /// [1, 2, 3, 4].find((x: int) -> bool { x > 2 })   // 3
    /// [1, 2, 3].find((x: int) -> bool { x > 9 })      // null
    /// ```
    function find<E>(self, predicate: (T) -> bool throws E) -> T? throws E {
        own items = self.slice(0, self.length());
        own n = items.length();
        own i = 0;
        while (i < n) {
            own x = items[i];
            if (predicate(x)) {
                return x;
            }
            i += 1;
        }
        null
    }

    /// Returns the index of the first element matching `predicate`, or `null`
    /// if none does.
    ///
    /// Scans left to right and short-circuits on the first match. JavaScript's
    /// `findIndex`, but a miss is `null` rather than `-1`.
    ///
    /// # Examples
    /// ```baml
    /// [1, 2, 3, 4].find_index((x: int) -> bool { x > 2 })   // 2
    /// [1, 2].find_index((x: int) -> bool { x > 9 })         // null
    /// ```
    function find_index<E>(self, predicate: (T) -> bool throws E) -> int? throws E {
        own items = self.slice(0, self.length());
        own n = items.length();
        own i = 0;
        while (i < n) {
            if (predicate(items[i])) {
                return i;
            }
            i += 1;
        }
        null
    }

    /// Returns the *last* element matching `predicate`, or `null` if none does.
    ///
    /// Like `find`, but scans right to left. A nullable `T` makes the result
    /// ambiguous the same way; use `find_last_index` there.
    ///
    /// # Examples
    /// ```baml
    /// [1, 2, 3, 4].find_last((x: int) -> bool { x > 1 })   // 4
    /// [1, 2, 3].find_last((x: int) -> bool { x > 9 })      // null
    /// ```
    function find_last<E>(self, predicate: (T) -> bool throws E) -> T? throws E {
        own items = self.slice(0, self.length());
        own i = items.length() - 1;
        while (i >= 0) {
            own x = items[i];
            if (predicate(x)) {
                return x;
            }
            i -= 1;
        }
        null
    }

    /// Returns the index of the *last* element matching `predicate`, or `null`
    /// if none does.
    ///
    /// Like `find_index`, but scans right to left. The index is still counted
    /// from the front.
    ///
    /// # Examples
    /// ```baml
    /// [1, 2, 1, 2].find_last_index((x: int) -> bool { x == 1 })   // 2
    /// ```
    function find_last_index<E>(self, predicate: (T) -> bool throws E) -> int? throws E {
        own items = self.slice(0, self.length());
        own i = items.length() - 1;
        while (i >= 0) {
            if (predicate(items[i])) {
                return i;
            }
            i -= 1;
        }
        null
    }

    /// Returns `true` if the array contains an element equal to `item`. Scans
    /// left to right, stopping at the first match; `O(n)`.
    ///
    ///
    /// # Examples
    /// ```baml
    /// ```
    function includes(self, item: T) -> bool throws never {
        for (own element in self) {
            if (element == item) {
                return true;
            }
        }
        false
    }

    /// Returns the index of the first element equal to `item`, or `null` if
    /// there is none. `O(n)`.
    ///
    ///
    /// # Examples
    /// ```baml
    /// [10, 20, 30].index_of(20)   // 1
    /// [10, 20].index_of(99)       // null
    /// ```
    function index_of(self, item: T) -> int? throws never {
        for (own (index, element) in self.enumerate()) {
            if (element == item) {
                return index;
            }
        }
        null
    }

    /// Returns the index of the last element equal to `item`, or `null` if
    /// there is none.
    ///
    /// worst case.
    ///
    /// # Examples
    /// ```baml
    /// [10, 20, 10].last_index_of(10)   // 2
    /// [10, 20].last_index_of(99)       // null
    /// ```
    function last_index_of(self, item: T) -> int? throws never {
        own index = self.length() - 1;
        while (index >= 0) {
            if (index < self.length() && self[index] == item) {
                return index;
            }
            index -= 1;
        }
        null
    }

    /// Folds the array into a single value, starting from `initial`.
    ///
    /// Each element `t`, left to right, updates the accumulator to
    /// `reducer(acc, t)`; the final accumulator is returned. An empty array
    /// returns `initial` unchanged. The argument order is
    /// `(accumulator, element)`, as in JavaScript's
    /// [`reduce`](https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Array/reduce)
    /// — but `initial` is mandatory here, so reducing an empty array is never
    /// an error.
    ///
    /// # Examples
    /// ```baml
    /// [1, 2, 3, 4].reduce((acc: int, x: int) -> int { acc + x }, 0)   // 10
    /// [].reduce((acc: int, x: int) -> int { acc + x }, 42)            // 42
    /// ```
    function reduce<A, E>(self, reducer: (A, T) -> A throws E, initial: A) -> A throws E {
        own items = self.slice(0, self.length());
        own n = items.length();
        own acc = initial;
        own i = 0;
        while (i < n) {
            acc = reducer(acc, items[i]);
            i += 1;
        }
        acc
    }

    /// Maps each element to an array via `f`, then concatenates the results —
    /// one level of flattening, never more.
    ///
    /// Only the flattened result is allocated; the intermediate array of arrays
    /// never exists. This is JavaScript's
    /// [`flatMap`](https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Array/flatMap).
    ///
    /// # Examples
    /// ```baml
    /// [1, 2, 3].flat_map((x: int) -> int[] { [x, x * 10] })
    ///   // [1, 10, 2, 20, 3, 30]
    /// [1, 2].flat_map((x: int) -> int[] { [] })   // []
    /// ```
    function flat_map<U, E>(self, f: (T) -> U[] throws E) -> U[] throws E {
        own items = self.slice(0, self.length());
        own out: U[] = [];
        own n = items.length();
        own i = 0;
        while (i < n) {
            own sub = f(items[i]);
            own m = sub.length();
            own j = 0;
            while (j < m) {
                out.push(sub[j]);
                j += 1;
            }
            i += 1;
        }
        out
    }

    /// Removes every element, leaving `length() == 0`.
    ///
    /// The array object is emptied, not replaced, so every other reference to
    /// it observes the empty array too. Rebind to a fresh `[]` to leave the
    /// original alone.
    function clear(mut self) -> null throws never {
        own drops = root.sys._drops_in(self, -1, null);
        self._clear();
        root.sys._drop_from(drops, 0);
        null
    }

    /// (internal) Like `clear`, but every element has another owner by now.
    //baml:trust_me_bro
    function _clear(mut self) -> null throws never {
        `
            bb0: {
                _0 = heap.array_clear(copy _1);
                return;
            }
        `
    }

    /// Removes every element and returns them in a new array, leaving
    /// `length() == 0`.
    ///
    /// A swap with a new, empty array: the array object is emptied, not
    /// replaced, so every other reference to it observes the empty array too.
    /// The returned array is independent of `self`; the elements are moved
    /// as-is, not copied. `O(n)`.
    ///
    /// It isn't one step for other tasks: an element that another task adds
    /// during the call can be lost. Tasks that share an array must take turns,
    /// the ones that add to it too.
    ///
    /// # Examples
    /// ```baml
    /// own xs = [1, 2, 3];
    /// xs.take_all()   // [1, 2, 3]
    /// xs              // []
    /// xs.take_all()   // []
    /// ```
    function take_all(mut self) -> T[] throws never {
        own taken = self.slice(0, self.length());
        self._clear();
        taken
    }

    /// Removes and returns the first element, or `null` if the array is empty.
    ///
    /// `O(n)`, because every later element shifts forward — `pop` is the `O(1)`
    /// removal from the *back*. As with `pop`, a nullable `T` leaves `null`
    /// ambiguous between "empty" and "the first element was `null`".
    ///
    /// # Examples
    /// ```baml
    /// own xs = [1, 2, 3];
    /// xs.shift()      // 1
    /// xs              // [2, 3]
    /// [].shift()      // null
    /// ```
    function shift(mut self) -> T? throws never {
        self.remove_at(0)
    }

    /// Inserts `item` at the front of the array and returns the new length.
    ///
    /// `O(n)`, because every existing element shifts one position right —
    /// `push` is the `O(1)` insertion at the *back*.
    ///
    /// # Examples
    /// ```baml
    /// own xs = [2, 3];
    /// xs.unshift(1)   // 3   (new length)
    /// xs              // [1, 2, 3]
    /// ```
    function unshift(mut self, own item: T) -> int throws never {
        self.insert(item, 0) catch (e) {
            _ => self.length(),
        }
    }

    /// Inserts `item` at index `idx` and returns the new length. `O(n)`, since
    /// the elements at `[idx, length())` shift one position right.
    ///
    /// `idx` is an *insertion* position, so unlike `at` it accepts the whole
    /// closed range `[0, length()]` — inserting at `length()` is `push(item)`.
    /// Negative indices count from the end, so `-1` inserts *before* the last
    /// element and `-length()` at the front; the append position has no
    /// negative spelling.
    ///
    /// # Throws
    /// - `baml.errors.InvalidArgument` if `idx` falls outside
    ///   `[-length(), length()]`; `self` is left unchanged.
    ///
    /// # Examples
    /// ```baml
    /// own xs = [1, 2, 4];
    /// xs.insert(3, 2)        // 4   inserts 3 at index 2; xs is now [1, 2, 3, 4]
    /// xs.insert(9, -1)       // 5   inserts before the last; xs is now [1, 2, 3, 9, 4]
    /// xs.insert(0, 100)      // throws — idx beyond length
    /// ```
    function insert(mut self, own item: T, idx: int) -> int throws root.errors.InvalidArgument {
        self._insert(item, idx) catch (e) {
            root.errors.InvalidArgument => {
                root.sys._end(item);
                throw e;
            },
        }
    }

    /// (internal) Like `insert`, but leaves `item` to the caller when it throws.
    //baml:trust_me_bro
    function _insert(mut self, item: T, idx: int) -> int throws root.errors.InvalidArgument {
        `
            bb0: {
                _0 = do_not_use_heap_call array_insert(copy _1, copy _2, copy _3) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    /// Replaces the elements at `[start, start + count)` with the contents of
    /// `replace`.
    ///
    /// The replacement may be longer or shorter than `count`, so the array
    /// grows or shrinks; `count == 0` makes this a pure insertion at `start`.
    /// `start` is an insertion position, resolved exactly as `insert`'s `idx`:
    /// negatives count from the end, and the closed range
    /// `[-length(), length()]` is valid. A `start + count` past the end clamps
    /// `count` to `length() - start` rather than reporting it.
    ///
    /// Unlike JavaScript's
    /// [`Array.prototype.splice`](https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Array/splice),
    /// the removed elements are *not* returned — take a `slice` first if you
    /// need them. The elements of `replace` are moved in as-is, so a reference
    /// type stays shared between `replace` and `self`.
    ///
    /// # Throws
    /// - `baml.errors.InvalidArgument` if `start` falls outside
    ///   `[-length(), length()]`, or if `count` is negative; `self` is left
    ///   unchanged in both cases.
    ///
    /// # Examples
    /// ```baml
    /// own xs = [0, 1, 2, 3, 4];
    /// xs.splice(1, 2, [9, 9, 9])   // xs is now [0, 9, 9, 9, 3, 4]
    /// xs.splice(0, 0, [-1])        // pure insertion: [-1, 0, 9, 9, 9, 3, 4]
    /// xs.splice(-1, 1, [])         // removes the last element: [-1, 0, 9, 9, 9, 3]
    /// xs.splice(99, 0, [])         // throws — start out of range
    /// ```
    function splice(mut self, start: int, count: int, own replace: T[]) -> null
        throws root.errors.InvalidArgument
    {
        own first = if (start < 0) {
            self.length() + start
        } else {
            start
        };
        own drops = if (count > 0) {
            root.sys._drops_in(self.slice(first, first + count), -1, null)
        } else {
            []
        };
        self._splice(start, count, replace) catch (e) {
            root.errors.InvalidArgument => {
                root.sys._end(replace);
                throw e;
            },
        };
        root.sys._drop_from(drops, 0);
        null
    }

    /// (internal) Like `splice`, but leaves what it removes, and `replace` when
    /// it throws, to the caller.
    //baml:trust_me_bro
    function _splice(mut self, start: int, count: int, replace: T[]) -> null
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

/// An insertion-ordered collection of key-value pairs.
///
/// `Map<K, V>` is spelled `map<K, V>` in type position. Keys must implement
/// `baml.Hash` and `baml.ops.Equals`. Equal keys must hash equally,
/// and their hash and equality must stay stable while stored in the map.
/// JSON and SDK boundaries still require string-keyed maps.
///
/// Iteration order is the order in which keys were *first* inserted: `keys()`
/// and `values()` follow it, `set` on an existing key keeps that key's original
/// position, and `delete` preserves the order of the entries that remain. This
/// is how JavaScript's
/// [`Map`](https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Map)
/// and Python's `dict` behave — not the arbitrary order of a hash map.
///
/// Like arrays, maps are heap objects with reference semantics: a map passed to
/// a function or stored in another container is shared, and every mutating
/// method (`set`, `delete`, `clear`, …) is visible through every reference.
///
/// `m[key]` reads and `m[key] = v` writes through the map. Reading a key that
/// is not present raises `baml.panics.MapKeyNotFound`; writing one inserts it
/// at the end. `get` is the non-panicking read.
///
/// When `V` is nullable, a `null` returned by `get`, `set` or `delete` is
/// ambiguous between "no such key" and "the key's value is `null`". `has` is
/// the way to tell the two apart.
class Map<K, V> {
    /// Returns the number of entries. `O(1)`.
    //baml:trust_me_bro
    function length(self) -> int throws never {
        `
            bb0: {
                _0 = len(_1);
                return;
            }
        `
    }

    /// Returns `true` if the map contains an entry for `key`. `O(1)`.
    ///
    /// Prefer this to `get(key) != null`: a key mapped to `null` is present,
    /// but `get` cannot say so.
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

    /// Lazily yields keys in insertion order. The map is read as the iterator
    /// advances; call `collect()` to capture an array. The caller must prevent
    /// writes to the map during iteration, including writes from other tasks.
    function keys(self) -> root.iter.Iterator<Item = K, Error = never> throws never {
        self.entries().map((pair: (K, V)) -> K throws never {
            pair.0
        })
    }

    /// Lazily yields values in insertion order, sharing reference values with
    /// the map. Call `collect()` to capture an array. The caller must prevent
    /// writes to the map during iteration, including writes from other tasks.
    function values(self) -> root.iter.Iterator<Item = V, Error = never> throws never {
        self.entries().map((pair: (K, V)) -> V throws never {
            pair.1
        })
    }

    /// (internal) Returns every key and every value in one step, each in
    /// insertion order: the key at an index is the key of the value there.
    ///
    /// The compiler copies the operand of a map spread (`{ ...m }`) from this
    /// snapshot. One read under the map's lock means the copied entries are
    /// one state of the map: reading `keys()` and then `values()` would let
    /// another task change the map between the two reads, and pair a key with
    /// a value it never had. The values are not copied: a reference type is
    /// shared with the map.
    //baml:trust_me_bro
    function _entries(self) -> (K[], V[]) throws never {
        `
            bb0: {
                _0 = heap.map_entries(copy _1);
                return;
            }
        `
    }

    /// Lazily yields `(key, value)` pairs in insertion order. Each pair is read
    /// when the iterator advances; creating the iterator does not copy entries.
    /// Call `collect()` to capture an array. The caller must prevent writes to
    /// the map during iteration, including writes from other tasks.
    function entries(self) -> root.iter.Iterator<Item = (K, V), Error = never> throws never {
        self.iter()
    }

    /// (internal) Reads one insertion-ordered pair, or `null` past the end.
    /// The pair's declared slot types and reference sharing are preserved.
    //baml:trust_me_bro
    function _entry_at(self, index: int) -> (K, V)? throws never {
        `
            bb0: {
                _0 = heap.map_entry_at(copy _1, copy _2);
                return;
            }
        `
    }

    /// Builds a map from pairs in source order. A repeated key replaces its
    /// value while keeping its first insertion position. Source errors propagate.
    function from_entries<E>(entries: root.iter.Iterable<Item = (K, V), Error = E>) -> map<K, V>
        throws E
    {
        own result: map<K, V> = {};
        own iterator = entries.iter();
        while (true) {
            match (iterator.next()) {
                root.iter.Done => {
                    break;
                },
                own pair: (K, V) => {
                    result.set(pair.0, pair.1);
                },
            }
        }
        result
    }

    /// Inserts or replaces the entry for `key` and returns the previous value,
    /// or `null` if `key` was absent. `O(1)`.
    ///
    /// Replacing an existing key keeps its original position in iteration
    /// order; a new key is appended at the end. `self[key] = value` is the same
    /// operation, minus the previous value.
    ///
    /// # Examples
    /// ```baml
    /// own m: map<string, int> = {};
    /// m.set("a", 1)         // null  (was absent)
    /// m.set("a", 2)         // 1     (returns the old value)
    /// ```
    //baml:trust_me_bro
    function set(mut self, own key: K, own value: V) -> V? throws never {
        `
            bb0: {
                _0 = do_not_use_heap_call map_set(copy _1, copy _2, copy _3) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    /// Returns the value for `key`, or `null` if the key is absent. `O(1)`.
    ///
    /// The non-panicking counterpart of `self[key]`, which raises
    /// `baml.panics.MapKeyNotFound` where `get` returns `null`.
    ///
    /// # Examples
    /// ```baml
    /// own m: map<string, int> = {"a": 1};
    /// m.get("a")     // 1
    /// m.get("b")     // null
    /// ```
    //baml:trust_me_bro
    function get(self, key: K) -> V? lends { self } throws never {
        `
            bb0: {
                _0 = do_not_use_heap_call map_get(copy _1, copy _2) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    /// Reads `key`, raising `baml.panics.MapKeyNotFound` if it is absent.
    //baml:trust_me_bro
    function index(self, key: K) -> V lends { self } throws never {
        `
            bb0: {
                _0 = do_not_use_heap_call map_index(copy _1, copy _2) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    /// Removes the entry for `key` and returns its value, or `null` if the key
    /// was absent.
    ///
    /// The entries that remain keep their insertion order, which costs `O(n)`:
    /// everything after the removed entry shifts down. An order-scrambling
    /// `O(1)` removal is deliberately not offered — iteration order is part of
    /// this type's contract.
    ///
    /// # Examples
    /// ```baml
    /// own m: map<string, int> = {"a": 1, "b": 2};
    /// m.delete("a")     // 1
    /// m.delete("a")     // null  (already gone)
    /// ```
    //baml:trust_me_bro
    function delete(mut self, key: K) -> V? throws never {
        `
            bb0: {
                _0 = do_not_use_heap_call map_delete(copy _1, copy _2) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    /// Returns the value for `key`, inserting `default` first if the key was
    /// absent. Python's
    /// [`dict.setdefault`](https://docs.python.org/3/library/stdtypes.html#dict.setdefault).
    ///
    /// The map is touched only on insertion, and the new key is appended at the
    /// end of the iteration order.
    ///
    /// `default` is an ordinary argument, so it is evaluated at the call site
    /// whether or not it ends up being inserted. Guard an expensive or
    /// side-effecting default behind `has` yourself.
    ///
    /// # Examples
    /// ```baml
    /// own m: map<string, int> = {};
    /// m.get_or_insert("k", 10)   // 10  (inserted)
    /// m.get_or_insert("k", 99)   // 10  (existing — `99` ignored)
    /// ```
    function get_or_insert(mut self, own key: K, own default: V) -> V lends mut { mut self }
        throws never
    {
        own before = self.length();
        own value = self._get_or_insert(key, default);
        if (self.length() == before) {
            root.sys._end(key);
            root.sys._end(default);
        }
        value
    }

    /// (internal) Like `get_or_insert`, but leaves what it doesn't insert to the
    /// caller.
    //baml:trust_me_bro
    function _get_or_insert(mut self, key: K, default: V) -> V throws never {
        `
            bb0: {
                _0 = do_not_use_heap_call map_get_or_insert(copy _1, copy _2, copy _3) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    /// Removes every entry, leaving `length() == 0`.
    ///
    /// The map object is emptied, not replaced, so every other reference to it
    /// observes the empty map too. Rebind to a fresh `{}` to leave the original
    /// alone.
    function clear(mut self) -> null throws never {
        own drops = root.sys._drops_in(self, -1, null);
        self._clear();
        root.sys._drop_from(drops, 0);
        null
    }

    /// (internal) Like `clear`, but every entry has another owner by now.
    //baml:trust_me_bro
    function _clear(mut self) -> null throws never {
        `
            bb0: {
                _0 = heap.map_clear(copy _1);
                return;
            }
        `
    }

    /// Removes every entry and returns them in a new map, in the same order,
    /// leaving `length() == 0`.
    ///
    /// A swap with a new, empty map: the map object is emptied, not replaced,
    /// so every other reference to it observes the empty map too. The returned
    /// map is independent of `self`; the keys and values are moved as-is, not
    /// copied. `O(n)`.
    ///
    /// It isn't one step for other tasks: an entry that another task adds
    /// during the call can be lost. Tasks that share a map must take turns, the
    /// ones that add to it too.
    ///
    /// # Examples
    /// ```baml
    /// own m = { "a": 1, "b": 2 };
    /// m.take_all()   // {"a": 1, "b": 2}
    /// m              // {}
    /// m.take_all()   // {}
    /// ```
    function take_all(mut self) -> map<K, V> throws never {
        own taken: map<K, V> = { ...self };
        self._clear();
        taken
    }
}

/// An insertion-ordered collection of unique elements of `T`.
///
/// `Set<T>` is spelled `set<T>` in type position. Elements use the same hash
/// and equality contract as `map<K, V>` keys (`baml.ops.Equals`).
///
/// Iteration order is the order in which elements were *first* inserted:
/// re-adding an existing element keeps its original position, and `remove`
/// preserves the order of the remaining elements.
///
/// Like arrays and maps, sets are heap objects with reference semantics:
/// binding one to a second name or passing it to a function shares the same
/// set, so mutating methods (`add`, `remove`, `clear`) are visible through
/// every reference. Set operations (`union`, `intersection`, `difference`)
/// return a fresh set without mutating either input.
class Set<T> {
    /// Backing storage mapping each element to `null` in insertion order.
    _entries: map<T, null>,

    /// Returns a new, empty set.
    ///
    /// # Examples
    /// ```baml
    /// own s: set<int> = set.new();
    /// own s2 = baml.Set.new<string>();
    /// ```
    function new() -> Set<T> throws never {
        own entries: map<T, null> = {};
        Set<T> { _entries: entries }
    }

    /// Creates a set containing the unique elements of `items`, preserving
    /// first-seen order.
    ///
    /// # Examples
    /// ```baml
    /// own s = set.from([1, 2, 2, 3]);
    /// s.values()  // [1, 2, 3]
    /// ```
    function from(items: T[]) -> Set<T> throws never {
        own entries: map<T, null> = {};
        for (own item in items) {
            entries.set(item, null);
        }
        Set<T> { _entries: entries }
    }

    /// Inserts `item` into the set. Returns `true` if `item` was newly
    /// inserted, or `false` if it was already present. `O(1)`.
    function add(mut self, own item: T) -> bool throws never {
        if (self._entries.has(item)) {
            return false;
        }
        self._entries.set(item, null);
        true
    }

    /// Returns `true` if the set contains `item`. `O(1)`.
    function has(self, item: T) -> bool throws never {
        self._entries.has(item)
    }

    /// Removes `item` from the set. Returns `true` if `item` was present and
    /// removed, or `false` if it was absent. Preserves the insertion order of
    /// the remaining elements.
    function remove(mut self, item: T) -> bool throws never {
        if (!self._entries.has(item)) {
            return false;
        }
        self._entries.delete(item);
        true
    }

    /// Returns the number of elements in the set. `O(1)`.
    function length(self) -> int throws never {
        self._entries.length()
    }

    /// Returns `true` if the set has no elements. `O(1)`.
    /// baml:$trace=trace.hidden
    function is_empty(self) -> bool throws never {
        self._entries.length() == 0
    }

    /// Removes every element from the set, leaving `length() == 0`.
    function clear(mut self) -> void throws never {
        self._entries.clear();
    }

    /// Returns the elements of the set as an array in insertion order.
    function values(self) -> T[] throws never {
        self._entries.keys().collect()
    }

    /// Returns a new set containing every element present in `self` or
    /// `other`, preserving `self`'s insertion order followed by new elements
    /// from `other`. Neither input is mutated.
    function union(self, other: Set<T>) -> Set<T> throws never {
        own entries: map<T, null> = {};
        for (own item in self._entries.keys()) {
            entries.set(item, null);
        }
        for (own item in other._entries.keys()) {
            entries.set(item, null);
        }
        Set<T> { _entries: entries }
    }

    /// Returns a new set containing elements present in both `self` and
    /// `other`, preserving `self`'s insertion order. Neither input is mutated.
    function intersection(self, other: Set<T>) -> Set<T> throws never {
        own entries: map<T, null> = {};
        for (own item in self._entries.keys()) {
            if (other._entries.has(item)) {
                entries.set(item, null);
            }
        }
        Set<T> { _entries: entries }
    }

    /// Returns a new set containing elements present in `self` but not in
    /// `other`, preserving `self`'s insertion order. Neither input is mutated.
    function difference(self, other: Set<T>) -> Set<T> throws never {
        own entries: map<T, null> = {};
        for (own item in self._entries.keys()) {
            if (!other._entries.has(item)) {
                entries.set(item, null);
            }
        }
        Set<T> { _entries: entries }
    }

    implements root.iter.Iterable {
        type Item = T;
        type Error = never;

        /// Returns a lazy iterator over this set's elements in insertion order.
        /// baml:$trace=trace.hidden
        function iter(self) -> root.iter.Iterator<Item = T, Error = never> throws never {
            self._entries.keys()
        }
    }

    implements root.ops.Equals {
        /// Returns `true` if `self` and `other` contain the same elements,
        /// regardless of insertion order.
        function eq(self, other: Self) -> bool throws never {
            if (self._entries.length() != other._entries.length()) {
                return false;
            }
            for (own item in self._entries.keys()) {
                if (!other._entries.has(item)) {
                    return false;
                }
            }
            true
        }

        /// Feeds an order-independent hash of the set's elements into `state`.
        function hash(self, state: root.hash.Hasher) -> void throws never {
            root._hash_structural_default(self._entries, state)
        }
    }

    implements root.ToString {
        function to_string(self) -> string throws never {
            "set {" + self.values().join(", ") + "}"
        }
    }
}

/// Summation for numeric arrays.
///
/// Implemented for `int[]`, summing to `int`, and `float[]`, summing to
/// `float`. `Sum` is the element's own numeric type, so `xs.sum()` stays in the
/// array's number domain with no implicit widening: `int` and `float` are
/// distinct types, and there is deliberately no `int[] -> float` sum. To sum
/// integer data as floats, map first —
/// `ints.map((x: int) -> float { x * 1.0 }).sum()`.
interface Summable {
    /// The result of summing `self`.
    type Sum;

    /// Adds every element left to right, starting from the additive identity,
    /// so an empty collection sums to that identity.
    ///
    /// An implementation over a bounded integer type overflows the same way
    /// repeated `+` does (`int` wraps). See each implementation for its range
    /// behaviour.
    function sum(self) -> Self.Sum throws never;
}

implement Summable for int[] {
    type Sum = int;

    /// Adds every element left to right starting from `0`, so an empty array
    /// sums to `0`.
    ///
    /// The total wraps exactly as repeated `+` does. Fold with a `bigint`
    /// accumulator, or map to `float`, when the values can grow past `int`.
    ///
    /// # Examples
    /// ```baml
    /// [1, 2, 3].sum()   // 6
    /// [].sum()          // 0
    /// ```
    function sum(self) -> int throws never {
        own total = 0;
        for (own x in self) {
            total += x;
        }
        total
    }
}

implement Summable for float[] {
    type Sum = float;

    /// Adds every element left to right starting from `0.0`, so an empty array
    /// sums to `0.0`.
    ///
    /// Plain sequential IEEE 754 addition with no compensation: the result
    /// depends on the element order, and a `NaN` or infinity anywhere in the
    /// array propagates to the total. Unlike `int[].sum()` there is no range to
    /// leave — a total too large to represent becomes an infinity rather than
    /// panicking.
    ///
    /// # Examples
    /// ```baml
    /// [1.0, 2.0, 3.0].sum()   // 6.0
    /// [].sum()                // 0.0
    /// ```
    function sum(self) -> float throws never {
        own total = 0.0;
        for (own x in self) {
            total += x;
        }
        total
    }
}

/// Statistical reductions for `float[]`.
///
/// Unlike `Summable`, which also covers `int[]`, this interface has a single
/// implementor: `mean` and `median` are defined only for `float[]`. It exists
/// so the reductions attach as methods — `xs.mean()`, `xs.median()` — to the
/// structural `float[]` type. Both reject the empty array rather than inventing
/// a value for it.
interface FloatStats {
    /// The arithmetic mean (average) of `self`.
    ///
    /// # Throws
    /// - `baml.errors.InvalidArgument` when `self` is empty — the mean of no
    ///   elements is undefined.
    function mean(self) -> float throws root.errors.InvalidArgument;

    /// The median of `self`: the middle element once the values are ordered, or
    /// the mean of the two middle elements when the count is even.
    ///
    /// # Throws
    /// - `baml.errors.InvalidArgument` when `self` is empty.
    function median(self) -> float throws root.errors.InvalidArgument;
}

implement FloatStats for float[] {
    /// Returns the arithmetic mean (average) of `self`.
    ///
    /// Computed as `self.sum() / self.length()` — one sequential IEEE 754 pass
    /// then a single divide — so it inherits `float[].sum()`'s order
    /// sensitivity and propagates any `NaN` or infinity in the input.
    ///
    /// # Throws
    /// - `baml.errors.InvalidArgument` when `self` is empty, because the mean
    ///   of no elements is undefined. It is an error rather than a `NaN` so the
    ///   caller has to decide what an empty sample means.
    ///
    /// # Examples
    /// ```baml
    /// [1.0, 2.0, 3.0, 4.0].mean()   // 2.5
    /// [].mean()                     // throws InvalidArgument
    /// ```
    function mean(self) -> float throws root.errors.InvalidArgument {
        if (self.length() == 0) {
            throw root.errors.InvalidArgument {
                message: "float[].mean: cannot take the mean of an empty array",
            };
        }
        Summable.sum(self) / self.length()
    }

    /// Returns the median (the middle value) of `self`.
    ///
    /// The elements are copied and sorted ascending by BAML's total float
    /// order, matching `float[].sort()`, so the caller's array is left
    /// untouched. An odd element count yields the single middle element; an
    /// even count yields the arithmetic mean of the two middle elements,
    /// computed so the intermediate sum cannot overflow. The total order places
    /// `NaN` above every number, so a `NaN` element shifts the middle; the
    /// result is `NaN` only when a `NaN` is itself a middle element.
    ///
    /// # Throws
    /// - `baml.errors.InvalidArgument` when `self` is empty.
    ///
    /// # Examples
    /// ```baml
    /// [3.0, 1.0, 2.0].median()        // 2.0  (odd count)
    /// [1.0, 2.0, 3.0, 4.0].median()   // 2.5  (mean of the two middles)
    /// [].median()                     // throws InvalidArgument
    /// ```
    function median(self) -> float throws root.errors.InvalidArgument {
        own n = self.length();
        if (n == 0) {
            throw root.errors.InvalidArgument {
                message: "float[].median: cannot take the median of an empty array",
            };
        }
        own sorted = self.slice(0, n);
        sorted.sort_by((a: float, b: float) -> root.ops.Ordering throws never {
            a.cmp(b)
        });
        own mid = n / 2;
        if (n % 2 == 1) {
            return sorted[mid];
        }
        own a = sorted[mid - 1];
        own b = sorted[mid];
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
