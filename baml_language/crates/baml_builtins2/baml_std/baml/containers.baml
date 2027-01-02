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
/// (internal) Constrains `Array.filled` to cloneable element types without
/// shadowing `Array`'s class type parameter `T`.
interface _CloneInto<Out> {
    function _clone_into(self) -> Out throws never;
}

implement<X extends root.Clone> _CloneInto<X> for X {
    function _clone_into(self) -> X throws never {
        self.clone()
    }
}

//baml:internal
//baml:trust_me_bro
function _array_with_capacity<E>(length: int) -> E[] throws never {
    `
        bb0: {
            _0 = do_not_use_heap_call array_with_capacity(copy _1) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

class Array<T> {
    /// Returns an array of `length` elements, each an independent clone of `value`.
    ///
    /// Requires `T` to implement `baml.Clone`. Zero or negative `length` produces
    /// an empty array without cloning `value`.
    ///
    /// # Parameters
    /// - `length`: how many elements to create. Zero or negative produces an
    ///   empty array.
    /// - `value`: the value cloned into every slot.
    ///
    /// # Panics
    /// - `baml.panics.AllocFailure` if `length` elements cannot be allocated.
    ///
    /// # Examples
    /// ```baml
    /// baml.Array.filled(3, 0)     // [0, 0, 0]
    /// baml.Array.filled(-1, 0)    // []
    /// ```
    function filled<U extends _CloneInto<T>>(length: int, value: U) -> T[] throws never {
        own out: T[] = _array_with_capacity<T>(length);
        own i = 0;
        while (i < length) {
            out.push(value._clone_into());
            i += 1;
        }
        out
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
    function generate<E>(length: int, mut f: mut (int) -> T throws E) -> T[] throws E {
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
                _0 = heap.array_at(borrow _1, copy _2);
                _0 = heap.mark_borrowed(borrow _0);
                lend _0;
            }
        `
    }

    /// Appends `item` to the end of the array and returns the new length.
    /// Amortized `O(1)`.
    //baml:trust_me_bro
    function push(mut self, own item: T) -> int throws never {
        `
            bb0: {
                _0 = heap.array_push(borrow mut _1, own _2);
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
                _0 = heap.array_pop(borrow mut _1);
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
    /// let xs = [10, 20, 30];
    /// xs.remove_at(1)   // 20   xs is now [10, 30]
    /// xs.remove_at(-1)  // 30   xs is now [10]
    /// xs.remove_at(99)  // null
    /// ```
    //baml:trust_me_bro
    function remove_at(mut self, index: int) -> T? throws never {
        `
            bb0: {
                _0 = heap.array_remove_at(borrow mut _1, copy _2);
                return;
            }
        `
    }

    //baml:internal
    //baml:trust_me_bro
    function _pop_unchecked(mut self) -> T throws never {
        `
            bb0: {
                _0 = heap.array_pop(borrow mut _1);
                return;
            }
        `
    }

    //baml:internal
    //baml:trust_me_bro
    function _remove_at_unchecked(mut self, index: int) -> T throws never {
        `
            bb0: {
                _0 = heap.array_remove_at(borrow mut _1, copy _2);
                return;
            }
        `
    }

    //baml:internal
    //baml:trust_me_bro
    function _reverse_in_place(mut self) -> null throws never {
        `
            bb0: {
                _0 = heap.array_reverse_in_place(borrow mut _1);
                return;
            }
        `
    }

    /// Removes and returns the element at `index`.
    ///
    /// Negative indices count from the end (`-1` is the last element). `O(n)`,
    /// because later elements shift backward — `pop` is the `O(1)` removal
    /// from the end.
    ///
    /// # Throws
    /// - `baml.errors.InvalidArgument` if `index` is out of bounds.
    function remove(mut self, index: int) -> T throws root.errors.InvalidArgument {
        own len = self.length();
        own i = if (index < 0) { len + index } else { index };
        if (i < 0 || i >= len) {
            throw root.errors.InvalidArgument {
                message: `index ${index} out of bounds for array of length ${len}`,
            };
        }
        self._remove_at_unchecked(i)
    }

    /// Swaps the elements at indices `i` and `j` in place.
    ///
    /// Negative indices count from the end (`-1` is the last element).
    ///
    /// # Throws
    /// - `baml.errors.InvalidArgument` if either index is out of bounds.
    function swap(mut self, i: int, j: int) -> void throws root.errors.InvalidArgument {
        own len = self.length();
        own a = if (i < 0) { len + i } else { i };
        own b = if (j < 0) { len + j } else { j };
        if (a < 0 || a >= len) {
            throw root.errors.InvalidArgument {
                message: `index ${i} out of bounds for array of length ${len}`,
            };
        }
        if (b < 0 || b >= len) {
            throw root.errors.InvalidArgument {
                message: `index ${j} out of bounds for array of length ${len}`,
            };
        }
        if (a != b) {
            own lo = if (a < b) { a } else { b };
            own hi = if (a < b) { b } else { a };
            own vhi = self.remove(hi);
            own vlo = self.remove(lo);
            self.insert(own vhi, lo);
            self.insert(own vlo, hi);
        }
    }

    /// Calls `fn` once for each element, left to right.
    function for_each<E>(self, mut fn: mut (T) -> void throws E) -> void throws E {
        for (borrow x in self) {
            fn(x);
        }
    }

    /// Returns the non-null results of `fn` — mapping and filtering in one
    /// pass.
    ///
    /// A `null` result drops that element, which makes a mapped-to `null`
    /// indistinguishable from a drop when `U` is itself nullable. For a lazy
    /// version, use `iter().filter_map(fn)`.
    function filter_map<U, E>(self, mut fn: mut (T) -> U? throws E) -> U[] throws E {
        own out: U[] = [];
        for (borrow x in self) {
            match (own fn(x)) {
                null => {},
                own y: U => {
                    out.push(own y);
                },
            }
        }
        out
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
    /// that throws therefore leaves `self` in its pre-sort order.
    ///
    /// # Examples
    ///
    /// ```baml
    /// xs.sort_by((a: int, b: int) -> baml.ops.Ordering throws never { a.cmp(b) })
    /// ```
    function sort_by<E>(mut self, compare: (T, T) -> root.ops.Ordering throws E) -> T[]
        lends mut { mut self }
        throws E
    {
        own n = self.length();
        if (n <= 1) {
            lend self;
        }
        own source: int[] = [];
        own k = 0;
        while (k < n) {
            source.push(k);
            k += 1;
        }
        own merged: int[] = [];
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
                    match (compare(self[source[left]], self[source[right]])) {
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
            source = merged.take_all();
            width *= 2;
        }
        own snapshot = self.take_all();
        own slots: T[][] = [];
        while (snapshot.length() > 0) {
            slots.push([snapshot._pop_unchecked()]);
        }
        for (own idx in source) {
            self.push(slots[n - 1 - idx]._pop_unchecked());
        }
        lend self;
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
    /// throws leaves `self` in its pre-sort order.
    ///
    /// The key type must implement `baml.ops.Compare`, whose ordering is total
    /// and `throws never`, so the only error is the key callback's own `E`.
    function sort_by_key<U extends root.ops.Compare, E>(mut self, key: (T) -> U throws E) -> T[]
        lends mut { mut self }
        throws E
    {
        own n = self.length();
        if (n <= 1) {
            lend self;
        }
        own keys: U[] = [];
        for (borrow item in self) {
            keys.push(key(item));
        }
        own order: int[] = [];
        own k = 0;
        while (k < n) {
            order.push(k);
            k += 1;
        }
        order.sort_by((a: int, b: int) -> root.ops.Ordering throws never {
            keys[a].cmp(keys[b])
        });
        own items = self.take_all();
        own slots: T[][] = [];
        while (items.length() > 0) {
            slots.push([items._pop_unchecked()]);
        }
        for (own idx in order) {
            self.push(slots[n - 1 - idx]._pop_unchecked());
        }
        lend self;
    }

    /// (internal) Raw shallow slice used by `take_all`, `splice`, and internal
    /// stdlib snapshots of non-`Drop` handles. Never expose for arbitrary `T`.
    //baml:internal
    //baml:trust_me_bro
    function _slice_raw(self, start: int, end: int) -> T[] throws never {
        `
            bb0: {
                _0 = heap.array_slice(borrow _1, copy _2, copy _3);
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
                _0 = do_not_use_heap_call array_join(borrow _1, borrow _2) -> [bb1];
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
    function map<U, E>(self, mut f: mut (T) -> U throws E) -> U[] throws E {
        own out: U[] = [];
        for (borrow x in self) {
            out.push(f(x));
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
    function some<E>(self, mut predicate: mut (T) -> bool throws E) -> bool throws E {
        for (borrow x in self) {
            if (predicate(x)) {
                return true;
            }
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
    function every<E>(self, mut predicate: mut (T) -> bool throws E) -> bool throws E {
        for (borrow x in self) {
            if (!predicate(x)) {
                return false;
            }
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
    function find<E>(self, mut predicate: mut (T) -> bool throws E) -> T? lends { self } throws E {
        for (borrow x in self) {
            if (predicate(x)) {
                lend x;
            }
        }
        lend null;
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
    function find_index<E>(self, mut predicate: mut (T) -> bool throws E) -> int? throws E {
        own i = 0;
        while (i < self.length()) {
            if (predicate(self[i])) {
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
    function find_last<E>(self, mut predicate: mut (T) -> bool throws E) -> T?
        lends { self }
        throws E
    {
        own i = self.length() - 1;
        while (i >= 0) {
            if (i < self.length() && predicate(self[i])) {
                lend self[i];
            }
            i -= 1;
        }
        lend null;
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
    function find_last_index<E>(self, mut predicate: mut (T) -> bool throws E) -> int? throws E {
        own i = self.length() - 1;
        while (i >= 0) {
            if (i < self.length() && predicate(self[i])) {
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
        own i = 0;
        while (i < self.length()) {
            if (self[i] == item) {
                return true;
            }
            i += 1;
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
        own i = 0;
        while (i < self.length()) {
            if (self[i] == item) {
                return i;
            }
            i += 1;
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
    function reduce<A, E>(self, mut reducer: mut (A, T) -> A throws E, own initial: A) -> A throws E {
        own acc = initial;
        for (borrow x in self) {
            acc = reducer(acc, x);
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
    function flat_map<U, E>(self, mut f: mut (T) -> U[] throws E) -> U[] throws E {
        own out: U[] = [];
        for (borrow x in self) {
            for (own y in f(x)) {
                out.push(own y);
            }
        }
        out
    }

    /// (internal) Resets length to 0 without running element drops.
    //baml:internal
    //baml:trust_me_bro
    function _clear_raw(mut self) -> null throws never {
        `
            bb0: {
                _0 = heap.array_clear(borrow mut _1);
                return;
            }
        `
    }

    /// Removes every element, leaving `length() == 0`, and deterministically
    /// drops any removed `baml.Drop` elements.
    ///
    /// The array object is emptied, not replaced, so every other reference to
    /// it observes the empty array too. Rebind to a fresh `[]` to leave the
    /// original alone.
    function clear(mut self) -> null throws never {
        own _ = self.take_all();
        null
    }

    /// Removes every element and returns them in a new array, leaving
    /// `length() == 0`.
    ///
    /// A swap with a new, empty array: the array object is emptied, not
    /// replaced, so every other reference to it observes the empty array too.
    /// The returned array is independent of `self`; the elements are moved
    /// as-is, not copied. `O(n)`.
    ///
    /// # Examples
    /// ```baml
    /// let xs = [1, 2, 3];
    /// xs.take_all()   // [1, 2, 3]
    /// xs              // []
    /// xs.take_all()   // []
    /// ```
    function take_all(mut self) -> T[] throws never {
        own taken = self._slice_raw(0, self.length());
        self._clear_raw();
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
    /// let xs = [1, 2, 3];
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
    /// let xs = [2, 3];
    /// xs.unshift(1)   // 3   (new length)
    /// xs              // [1, 2, 3]
    /// ```
    function unshift(mut self, own item: T) -> int throws never {
        self.insert(own item, 0) catch (e) {
            _ => self.length(),
        }
    }

    //baml:internal
    //baml:trust_me_bro
    function _insert_raw(mut self, own item: T, idx: int) -> int
        throws root.errors.InvalidArgument
    {
        `
            bb0: {
                _0 = do_not_use_heap_call array_insert(borrow mut _1, own _2, copy _3) -> [bb1];
            }
            bb1: {
                return;
            }
        `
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
    /// let xs = [1, 2, 4];
    /// xs.insert(3, 2)        // 4   inserts 3 at index 2; xs is now [1, 2, 3, 4]
    /// xs.insert(9, -1)       // 5   inserts before the last; xs is now [1, 2, 3, 9, 4]
    /// xs.insert(0, 100)      // throws — idx beyond length
    /// ```
    function insert(mut self, own item: T, idx: int) -> int throws root.errors.InvalidArgument {
        own len = self.length();
        own pos = if (idx < 0) { len + idx } else { idx };
        if (pos < 0 || pos > len) {
            throw root.errors.InvalidArgument {
                message: `Array.insert: index ${idx} out of range for length ${len}`,
            };
        }
        self._insert_raw(own item, pos)
    }

    //baml:internal
    //baml:trust_me_bro
    function _splice_raw(mut self, start: int, count: int, own replace: T[]) -> null
        throws root.errors.InvalidArgument
    {
        `
            bb0: {
                _0 = do_not_use_heap_call array_splice(borrow mut _1, copy _2, copy _3, own _4) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    /// Replaces the elements at `[start, start + count)` with the contents of
    /// `replace`, deterministically dropping any removed `baml.Drop` elements.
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
    /// need them.
    ///
    /// # Throws
    /// - `baml.errors.InvalidArgument` if `start` falls outside
    ///   `[-length(), length()]`, or if `count` is negative; `self` is left
    ///   unchanged in both cases.
    ///
    /// # Examples
    /// ```baml
    /// let xs = [0, 1, 2, 3, 4];
    /// xs.splice(1, 2, [9, 9, 9])   // xs is now [0, 9, 9, 9, 3, 4]
    /// xs.splice(0, 0, [-1])        // pure insertion: [-1, 0, 9, 9, 9, 3, 4]
    /// xs.splice(-1, 1, [])         // removes the last element: [-1, 0, 9, 9, 9, 3]
    /// xs.splice(99, 0, [])         // throws — start out of range
    /// ```
    function splice(mut self, start: int, count: int, own replace: T[]) -> null
        throws root.errors.InvalidArgument
    {
        if (count < 0) {
            throw root.errors.InvalidArgument {
                message: `Array.splice: count ${count} must be non-negative`,
            };
        }
        own len = self.length();
        own pos = if (start < 0) { len + start } else { start };
        if (pos < 0 || pos > len) {
            throw root.errors.InvalidArgument {
                message: `Array.splice: start ${start} out of range for length ${len}`,
            };
        }
        own avail = len - pos;
        own del = if (count < avail) { count } else { avail };
        own removed: T[] = if (del > 0) { self._slice_raw(pos, pos + del) } else { [] };
        self._splice_raw(pos, del, own replace);
        null
    }
}

/// Copying operations on arrays whose elements implement `baml.Clone`.
interface ArrayCloneOps {
    /// The array's element type.
    type Elem;

    /// Returns clones of the elements of `self` followed by clones of the
    /// elements of `other`. Neither input is mutated.
    function concat(self, other: Self) -> Self throws never;

    /// Returns clones of the elements matching `predicate`, in order.
    function filter<E>(self, mut predicate: mut (Self.Elem) -> bool throws E) -> Self throws E;

    /// Returns clones of the elements in reverse order.
    function reverse(self) -> Self throws never;

    /// Returns clones of the elements from `start` (inclusive) to `end` (exclusive).
    function slice(self, start: int, end: int) -> Self throws never;
}

implement<T extends root.Clone> ArrayCloneOps for T[] {
    type Elem = T;

    function concat(self, other: T[]) -> T[] throws never {
        own out: T[] = [];
        for (borrow x in self) {
            out.push(x.clone());
        }
        for (borrow y in other) {
            out.push(y.clone());
        }
        out
    }

    function filter<E>(self, mut predicate: mut (T) -> bool throws E) -> T[] throws E {
        own out: T[] = [];
        for (borrow x in self) {
            if (predicate(x)) {
                out.push(x.clone());
            }
        }
        out
    }

    function reverse(self) -> T[] throws never {
        own out: T[] = [];
        own i = self.length() - 1;
        while (i >= 0) {
            out.push(self[i].clone());
            i -= 1;
        }
        out
    }

    function slice(self, start: int, end: int) -> T[] throws never {
        own len = self.length();
        own s = if (start < 0) {
            own shifted = len + start;
            if (shifted < 0) { 0 } else if (shifted > len) { len } else { shifted }
        } else if (start > len) {
            len
        } else {
            start
        };
        own e = if (end < 0) {
            own shifted = len + end;
            if (shifted < 0) { 0 } else if (shifted > len) { len } else { shifted }
        } else if (end > len) {
            len
        } else {
            end
        };
        own out: T[] = [];
        own i = s;
        while (i < e) {
            out.push(self[i].clone());
            i += 1;
        }
        out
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
                _0 = do_not_use_heap_call map_has(borrow _1, borrow _2) -> [bb1];
            }
            bb1: {
                return;
            }
        `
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
    //baml:internal
    //baml:trust_me_bro
    function _entries(self) -> (K[], V[]) throws never {
        `
            bb0: {
                _0 = heap.map_entries(borrow _1);
                return;
            }
        `
    }

    /// (internal) Reads one insertion-ordered pair, or `null` past the end.
    /// The pair's declared slot types and reference sharing are preserved.
    //baml:internal
    //baml:trust_me_bro
    function _entry_at(self, index: int) -> (K, V)? lends { self } throws never {
        `
            bb0: {
                _0 = heap.map_entry_at(borrow _1, copy _2);
                _0 = heap.mark_borrowed(borrow _0);
                lend _0;
            }
        `
    }

    /// Builds a map from pairs in source order. A repeated key replaces its
    /// value while keeping its first insertion position. Source errors propagate.
    function from_entries<E>(own entries: root.iter.Iterable<Item = (K, V), Error = E>) -> map<K, V>
        throws E
    {
        own result: map<K, V> = {};
        own iterator = entries.iter();
        while (true) {
            match (own iterator.next()) {
                root.iter.Done => {
                    break;
                },
                own pair: (K, V) => {
                    own (k, v) = pair;
                    result.set(own k, own v);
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
    /// let m: map<string, int> = {};
    /// m.set("a", 1)         // null  (was absent)
    /// m.set("a", 2)         // 1     (returns the old value)
    /// ```
    //baml:trust_me_bro
    function set(mut self, own key: K, own value: V) -> V? throws never {
        `
            bb0: {
                _0 = do_not_use_heap_call map_set(borrow mut _1, own _2, own _3) -> [bb1];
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
    /// let m: map<string, int> = {"a": 1};
    /// m.get("a")     // 1
    /// m.get("b")     // null
    /// ```
    //baml:trust_me_bro
    function get(self, key: K) -> V? lends { self } throws never {
        `
            bb0: {
                _0 = do_not_use_heap_call map_get(borrow _1, borrow _2) -> [bb1];
            }
            bb1: {
                _0 = heap.mark_borrowed(borrow _0);
                lend _0;
            }
        `
    }

    /// Reads `key`, raising `baml.panics.MapKeyNotFound` if it is absent.
    //baml:trust_me_bro
    function index(self, key: K) -> V lends { self } throws never {
        `
            bb0: {
                _0 = do_not_use_heap_call map_index(borrow _1, borrow _2) -> [bb1];
            }
            bb1: {
                _0 = heap.mark_borrowed(borrow _0);
                lend _0;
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
    /// let m: map<string, int> = {"a": 1, "b": 2};
    /// m.delete("a")     // 1
    /// m.delete("a")     // null  (already gone)
    /// ```
    //baml:trust_me_bro
    function delete(mut self, key: K) -> V? throws never {
        `
            bb0: {
                _0 = do_not_use_heap_call map_delete(borrow mut _1, borrow _2) -> [bb1];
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
    /// let m: map<string, int> = {};
    /// m.get_or_insert("k", 10)   // 10  (inserted)
    /// m.get_or_insert("k", 99)   // 10  (existing — `99` ignored)
    /// ```
    //baml:trust_me_bro
    function get_or_insert(mut self, own key: K, own default: V) -> V lends { self } throws never {
        `
            bb0: {
                _0 = do_not_use_heap_call map_get_or_insert(borrow mut _1, own _2, own _3) -> [bb1];
            }
            bb1: {
                _0 = heap.mark_borrowed(borrow _0);
                lend _0;
            }
        `
    }

    /// (internal) Empties backing storage without running element drops.
    //baml:internal
    //baml:trust_me_bro
    function _clear_raw(mut self) -> null throws never {
        `
            bb0: {
                _0 = heap.map_clear(borrow mut _1);
                return;
            }
        `
    }

    /// Removes every entry, leaving `length() == 0`, and deterministically
    /// drops any removed `baml.Drop` keys and values.
    ///
    /// The map object is emptied, not replaced, so every other reference to it
    /// observes the empty map too. Rebind to a fresh `{}` to leave the original
    /// alone.
    function clear(mut self) -> null throws never {
        own (keys, values) = self._entries();
        self._clear_raw();
        null
    }

    /// Removes every entry and returns them in a new map, in the same order,
    /// leaving `length() == 0`.
    ///
    /// A swap with a new, empty map: the map object is emptied, not replaced,
    /// so every other reference to it observes the empty map too. The returned
    /// map is independent of `self`; the keys and values are moved as-is, not
    /// copied. `O(n)`.
    ///
    /// # Examples
    /// ```baml
    /// let m = { "a": 1, "b": 2 };
    /// m.take_all()   // {"a": 1, "b": 2}
    /// m              // {}
    /// m.take_all()   // {}
    /// ```
    function take_all(mut self) -> map<K, V> throws never {
        own (keys, values) = self._entries();
        self._clear_raw();
        own rev_keys: K[] = [];
        own rev_values: V[] = [];
        while (keys.length() > 0) {
            rev_keys.push(keys._pop_unchecked());
            rev_values.push(values._pop_unchecked());
        }
        own taken: map<K, V> = {};
        while (rev_keys.length() > 0) {
            own k = rev_keys._pop_unchecked();
            own v = rev_values._pop_unchecked();
            taken.set(own k, own v);
        }
        taken
    }
}

/// Copying key iteration on maps whose keys implement `baml.Clone`.
interface MapKeyCloneOps<K> {
    /// Yields cloned keys in insertion order.
    function keys(self) -> root.iter.Iterator<Item = K, Error = never> throws never;
}

implement<K extends root.Clone, V> MapKeyCloneOps<K> for map<K, V> {
    function keys(self) -> root.iter.Iterator<Item = K, Error = never> throws never {
        own out: K[] = [];
        own n = self.length();
        own i = 0;
        while (i < n) {
            match (self._entry_at(i)) {
                null => {
                    break;
                },
                borrow pair => {
                    out.push(pair.0.clone());
                },
            }
            i += 1;
        }
        out.iter()
    }
}

/// Copying value iteration on maps whose values implement `baml.Clone`.
interface MapValueCloneOps<V> {
    /// Yields cloned values in insertion order.
    function values(self) -> root.iter.Iterator<Item = V, Error = never> throws never;
}

implement<K, V extends root.Clone> MapValueCloneOps<V> for map<K, V> {
    function values(self) -> root.iter.Iterator<Item = V, Error = never> throws never {
        own out: V[] = [];
        own n = self.length();
        own i = 0;
        while (i < n) {
            match (self._entry_at(i)) {
                null => {
                    break;
                },
                borrow pair => {
                    out.push(pair.1.clone());
                },
            }
            i += 1;
        }
        out.iter()
    }
}

/// Copying entry iteration on maps whose keys and values implement `baml.Clone`.
interface MapEntryCloneOps<K, V> {
    /// Yields cloned `(key, value)` pairs in insertion order.
    function entries(self) -> root.iter.Iterator<Item = (K, V), Error = never> throws never;
}

implement<K extends root.Clone, V extends root.Clone> MapEntryCloneOps<K, V> for map<K, V> {
    function entries(self) -> root.iter.Iterator<Item = (K, V), Error = never> throws never {
        own out: (K, V)[] = [];
        own n = self.length();
        own i = 0;
        while (i < n) {
            match (self._entry_at(i)) {
                null => {
                    break;
                },
                borrow pair => {
                    out.push((pair.0.clone(), pair.1.clone()));
                },
            }
            i += 1;
        }
        out.iter()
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
    mut _entries: map<T, null>,

    /// Returns a new, empty set.
    ///
    /// # Examples
    /// ```baml
    /// let s: set<int> = set.new();
    /// let s2 = baml.Set.new<string>();
    /// ```
    function new() -> Set<T> throws never {
        own entries: map<T, null> = {};
        Set<T> { _entries: own entries }
    }

    /// Creates a set containing the unique elements of `items`, preserving
    /// first-seen order.
    ///
    /// # Examples
    /// ```baml
    /// let s = set.from([1, 2, 2, 3]);
    /// s.values()  // [1, 2, 3]
    /// ```
    function from(own items: T[]) -> Set<T> throws never {
        own entries: map<T, null> = {};
        for (own item in items) {
            entries.set(own item, null);
        }
        Set<T> { _entries: own entries }
    }

    /// Inserts `item` into the set. Returns `true` if `item` was newly
    /// inserted, or `false` if it was already present. `O(1)`.
    function add(mut self, own item: T) -> bool throws never {
        if (self._entries.has(item)) {
            return false;
        }
        self._entries.set(own item, null);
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

    implements root.iter.Iterable {
        type Item = T;
        type Error = never;

        /// Returns a lazy iterator over this set's elements in insertion order.
        /// baml:$trace=trace.hidden
        function iter(own self) -> root.iter.Iterator<Item = T, Error = never> throws never {
            own (keys, _) = self._entries._entries();
            self._entries._clear_raw();
            keys.iter()
        }
    }

    implements root.ops.Equals {
        /// Returns `true` if `self` and `other` contain the same elements,
        /// regardless of insertion order.
        function eq(self, other: Self) -> bool throws never {
            if (self._entries.length() != other._entries.length()) {
                return false;
            }
            own n = self._entries.length();
            own i = 0;
            while (i < n) {
                match (self._entries._entry_at(i)) {
                    null => {
                        break;
                    },
                    borrow pair => {
                        if (!other._entries.has(pair.0)) {
                            return false;
                        }
                    },
                }
                i += 1;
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
            own parts: string[] = [];
            own n = self._entries.length();
            own i = 0;
            while (i < n) {
                match (self._entries._entry_at(i)) {
                    null => {
                        break;
                    },
                    borrow pair => {
                        parts.push(string.from(pair.0));
                    },
                }
                i += 1;
            }
            "set {" + parts.join(", ") + "}"
        }
    }
}

/// Copying operations on sets whose elements implement `baml.Clone`.
interface SetCloneOps {
    /// The set's element type.
    type Elem;

    /// Returns clones of the elements of the set as an array in insertion order.
    function values(self) -> Self.Elem[] throws never;

    /// Returns a new set containing clones of every element present in `self` or
    /// `other`, preserving `self`'s insertion order followed by new elements
    /// from `other`. Neither input is mutated.
    function union(self, other: Self) -> Self throws never;

    /// Returns a new set containing clones of elements present in both `self` and
    /// `other`, preserving `self`'s insertion order. Neither input is mutated.
    function intersection(self, other: Self) -> Self throws never;

    /// Returns a new set containing clones of elements present in `self` but not in
    /// `other`, preserving `self`'s insertion order. Neither input is mutated.
    function difference(self, other: Self) -> Self throws never;
}

implement<T extends root.Clone> SetCloneOps for Set<T> {
    type Elem = T;

    function values(self) -> T[] throws never {
        own out: T[] = [];
        own n = self._entries.length();
        own i = 0;
        while (i < n) {
            match (self._entries._entry_at(i)) {
                null => {
                    break;
                },
                borrow pair => {
                    out.push(pair.0.clone());
                },
            }
            i += 1;
        }
        out
    }

    function union(self, other: Set<T>) -> Set<T> throws never {
        own entries: map<T, null> = {};
        own n1 = self._entries.length();
        own i = 0;
        while (i < n1) {
            match (self._entries._entry_at(i)) {
                null => {
                    break;
                },
                borrow pair => {
                    entries.set(pair.0.clone(), null);
                },
            }
            i += 1;
        }
        own n2 = other._entries.length();
        own j = 0;
        while (j < n2) {
            match (other._entries._entry_at(j)) {
                null => {
                    break;
                },
                borrow pair => {
                    if (!entries.has(pair.0)) {
                        entries.set(pair.0.clone(), null);
                    }
                },
            }
            j += 1;
        }
        Set<T> { _entries: own entries }
    }

    function intersection(self, other: Set<T>) -> Set<T> throws never {
        own entries: map<T, null> = {};
        own n = self._entries.length();
        own i = 0;
        while (i < n) {
            match (self._entries._entry_at(i)) {
                null => {
                    break;
                },
                borrow pair => {
                    if (other._entries.has(pair.0)) {
                        entries.set(pair.0.clone(), null);
                    }
                },
            }
            i += 1;
        }
        Set<T> { _entries: own entries }
    }

    function difference(self, other: Set<T>) -> Set<T> throws never {
        own entries: map<T, null> = {};
        own n = self._entries.length();
        own i = 0;
        while (i < n) {
            match (self._entries._entry_at(i)) {
                null => {
                    break;
                },
                borrow pair => {
                    if (!other._entries.has(pair.0)) {
                        entries.set(pair.0.clone(), null);
                    }
                },
            }
            i += 1;
        }
        Set<T> { _entries: own entries }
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
        for (borrow x in self) {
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
        for (borrow x in self) {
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
