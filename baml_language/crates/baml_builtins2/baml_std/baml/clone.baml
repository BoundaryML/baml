/// Makes a second, independent value of the same type.
///
/// A class implements `baml.Clone` to say that it can be cloned. When the block
/// is empty, the compiler writes a `clone` that clones every field. It can't for
/// a class with a `drop`, or with a field that has no `clone`. A class without an
/// `implements baml.Clone` block has no `clone`.
///
/// ```baml
/// class Cart {
///   customer: string
///   items: string[]
///   implements baml.Clone {}
/// }
///
/// own saved = cart.clone();
/// cart.items.push("tea");   // `saved.items` is unchanged
/// ```
///
/// `int`, `bigint`, `float`, `bool`, `string` and `null` can't change, so their
/// clone is the value itself. A `uint8array` clones its bytes. `T[]` implements
/// `Clone` when `T` does, and `map<K, V>` when both `K` and `V` do. So does a
/// tuple of up to six, when every element does. An enum
/// always implements it, and a union does when every type in it does.
///
/// Unlike `baml.deep_copy`, which copies any value structurally, `clone` runs
/// the implementations. It doesn't track sharing: an object that a list holds
/// twice becomes two objects.
///
/// When another interface also gives a type a `clone`, a call says which one it
/// means: `value.upcast<Copier>().clone()`.
interface Clone {
    /// Returns a value equal in content to `self` that shares nothing with it
    /// that can change.
    function clone(self) -> Self throws never;
}

implement Clone for int {
    function clone(self) -> Self throws never {
        self
    }
}

implement Clone for bigint {
    function clone(self) -> Self throws never {
        self
    }
}

implement Clone for float {
    function clone(self) -> Self throws never {
        self
    }
}

implement Clone for bool {
    function clone(self) -> Self throws never {
        self
    }
}

implement Clone for string {
    function clone(self) -> Self throws never {
        self
    }
}

implement Clone for null {
    function clone(self) -> Self throws never {
        self
    }
}

// The `clone` of an enum. Every enum implements `Clone`: its values can't change.
function _clone_unchanging(value: unknown) -> unknown throws never {
    value
}

implement Clone for uint8array {
    /// Returns a new array with the same bytes.
    function clone(self) -> Self throws never {
        self.slice(0, self.length())
    }
}

implement<T extends Clone> Clone for T[] {
    /// Returns a new array holding a clone of each element, in order.
    ///
    /// # Examples
    /// ```baml
    /// own rows = [[1], [2]];
    /// own copy = rows.clone();
    /// rows[0].push(9);   // copy is still [[1], [2]]
    /// ```
    function clone(self) -> Self throws never {
        self.map((item: T) -> T throws never { item.clone() })
    }
}

implement<K extends Clone, V extends Clone> Clone for map<K, V> {
    /// Returns a new map holding a clone of each key and value, in the same
    /// order.
    ///
    /// # Examples
    /// ```baml
    /// own stock = { "tea": [1, 2] };
    /// own copy = stock.clone();
    /// stock["tea"].push(3);   // copy["tea"] is still [1, 2]
    /// ```
    function clone(self) -> Self throws never {
        // One read of the map, so a `clone` that writes to it changes nothing
        // here.
        own entries = self._entries();
        own keys = entries.0;
        own values = entries.1;
        own out: map<K, V> = {};
        own n = keys.length();
        own i = 0;
        while (i < n) {
            out.set(keys[i].clone(), values[i].clone());
            i += 1;
        }
        out
    }
}

implement<A extends Clone, B extends Clone> Clone for (A, B) {
    function clone(self) -> Self throws never {
        (self.0.clone(), self.1.clone())
    }
}

implement<A extends Clone, B extends Clone, C extends Clone> Clone for (A, B, C) {
    function clone(self) -> Self throws never {
        (self.0.clone(), self.1.clone(), self.2.clone())
    }
}

implement<A extends Clone, B extends Clone, C extends Clone, D extends Clone> Clone
    for (A, B, C, D)
{
    function clone(self) -> Self throws never {
        (
            self.0.clone(),
            self.1.clone(),
            self.2.clone(),
            self.3.clone(),
        )
    }
}

implement<A extends Clone, B extends Clone, C extends Clone, D extends Clone, E extends Clone> Clone
    for (A, B, C, D, E)
{
    function clone(self) -> Self throws never {
        (
            self.0.clone(),
            self.1.clone(),
            self.2.clone(),
            self.3.clone(),
            self.4.clone(),
        )
    }
}

implement<
    A extends Clone,
    B extends Clone,
    C extends Clone,
    D extends Clone,
    E extends Clone,
    F extends Clone,
> Clone for (A, B, C, D, E, F) {
    function clone(self) -> Self throws never {
        (
            self.0.clone(),
            self.1.clone(),
            self.2.clone(),
            self.3.clone(),
            self.4.clone(),
            self.5.clone(),
        )
    }
}
