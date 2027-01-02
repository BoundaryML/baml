/// A mutable, fixed-length array of bytes, each in the range 0–255.
///
/// The type for binary data: file contents, network payloads, encoded strings.
/// The length is set when the array is made. Assigning to an index and `sort`
/// modify the array in place; every other method here returns a new one.
///
/// The two ways of turning an `int` into a byte disagree deliberately. Assigning
/// to an index silently masks the value to the low 8 bits, as assigning into a
/// JavaScript typed array does, while `from_array` throws
/// `baml.errors.InvalidArgument` on anything outside 0–255.
///
/// JavaScript's [`Uint8Array`](https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Uint8Array),
/// Python's [`bytearray`](https://docs.python.org/3/library/stdtypes.html#bytearray).
class Uint8Array {
    /// Returns the number of bytes.
    //baml:trust_me_bro
    function length(self) -> int throws never {
        `
            bb0: {
                _0 = len(_1);
                return;
            }
        `
    }

    /// Returns the byte at `index`, or `null` if `index` is out of range.
    ///
    /// A negative `index` counts from the end, so `-1` is the last byte. This is
    /// JavaScript's [`at`](https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/TypedArray/at)
    /// with `null` in place of `undefined`.
    ///
    /// # Examples
    ///
    /// ```baml
    /// b"abc".at(0)   // 97
    /// b"abc".at(-1)  // 99
    /// b"abc".at(99)  // null
    /// ```
    function at(self, index: int) -> int? throws never {
        own len = self.length();
        own i = if (index < 0) { len + index } else { index };
        if (i < 0 || i >= len) {
            null
        } else {
            self[i]
        }
    }

    /// Returns a new array holding `self` followed by `other`.
    ///
    /// # Examples
    ///
    /// ```baml
    /// b"abc".concat(b"def")  // [97, 98, 99, 100, 101, 102]
    /// ```
    //baml:trust_me_bro
    function concat(self, other: uint8array) -> uint8array throws never {
        `
            bb0: {
                _0 = heap.bytes_concat(borrow _1, borrow _2);
                return;
            }
        `
    }

    /// Returns true if the array contains `item`.
    ///
    /// An `item` outside 0–255 is never present.
    ///
    /// # Examples
    ///
    /// ```baml
    /// b"abc".includes(98)  // true
    /// ```
    function includes(self, item: int) -> bool throws never {
        self.index_of(item) != null
    }

    /// Returns the index of the first occurrence of `item`, or `null` if it is
    /// absent. An `item` outside 0–255 is never present.
    ///
    /// # Examples
    ///
    /// ```baml
    /// b"abc".index_of(98)   // 1
    /// b"abc".index_of(122)  // null
    /// ```
    function index_of(self, item: int) -> int? throws never {
        if (item < 0 || item > 255) {
            return null;
        }
        own len = self.length();
        own i = 0;
        while (i < len) {
            if (self[i] == item) {
                return i;
            }
            i += 1;
        }
        null
    }

    /// Returns a new array with the bytes in reverse order.
    ///
    /// JavaScript's [`reverse`](https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/TypedArray/reverse)
    /// reverses in place; this leaves `self` alone.
    ///
    /// # Examples
    ///
    /// ```baml
    /// b"abc".reverse()  // b"cba"
    /// ```
    function reverse(self) -> uint8array throws never {
        own len = self.length();
        own out = uint8array.zeroes(len) catch (e) {
            _ => b"",
        };
        own i = 0;
        while (i < len) {
            out[i] = self[len - 1 - i];
            i += 1;
        }
        out
    }

    /// Returns the bytes in `[start, end)`.
    ///
    /// Either bound may be negative, counting from the end. Out-of-range bounds
    /// are clamped, and an `end` at or before `start` yields an empty array.
    ///
    /// # Examples
    ///
    /// ```baml
    /// b"hello".slice(0, 3)    // b"hel"
    /// b"hello".slice(-3, -1)  // b"ll"
    /// ```
    //baml:trust_me_bro
    function slice(self, start: int, end: int) -> uint8array throws never {
        `
            bb0: {
                _0 = heap.bytes_slice(borrow _1, copy _2, copy _3);
                return;
            }
        `
    }

    /// Creates an array of `size` zero bytes.
    ///
    /// # Throws
    ///
    /// - `baml.errors.InvalidArgument` if `size` is negative.
    ///
    /// # Panics
    ///
    /// - `baml.panics.AllocFailure` if `size` bytes cannot be allocated.
    ///
    /// # Examples
    ///
    /// ```baml
    /// uint8array.zeroes(3)  // [0, 0, 0]
    /// uint8array.zeroes(0)  // []
    /// ```
    //baml:trust_me_bro
    function zeroes(size: int) -> uint8array throws root.errors.InvalidArgument {
        `
            bb0: {
                _0 = do_not_use_heap_call bytes_zeroes(copy _1) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    /// Creates a `uint8array` from an array of integers, one byte per element.
    ///
    /// Unlike assigning to an index, this validates rather than masks.
    ///
    /// # Throws
    ///
    /// - `baml.errors.InvalidArgument` if any value is outside the range 0–255.
    ///
    /// # Examples
    ///
    /// ```baml
    /// uint8array.from_array([104, 101, 108, 108, 111])  // b"hello"
    /// uint8array.from_array([256])                      // throws — out of range
    /// ```
    function from_array(array: int[]) -> uint8array throws root.errors.InvalidArgument {
        own len = array.length();
        own out = uint8array.zeroes(len);
        own i = 0;
        while (i < len) {
            own n = array[i];
            if (n < 0 || n > 255) {
                throw root.errors.InvalidArgument {
                    message: `Value ${n} at index ${i} is out of range 0..=255`,
                };
            }
            out[i] = n;
            i += 1;
        }
        out
    }

    /// Returns the bytes as `int`s, each in the range 0–255.
    ///
    /// # Examples
    ///
    /// ```baml
    /// b"hi".to_array()  // [104, 105]
    /// ```
    function to_array(self) -> int[] throws never {
        own len = self.length();
        own out: int[] = [];
        own i = 0;
        while (i < len) {
            out.push(self[i]);
            i += 1;
        }
        out
    }

    /// Decodes a hexadecimal string such as `"deadbeef"` into bytes.
    ///
    /// Two characters per byte, in either case. Python's
    /// [`bytes.fromhex`](https://docs.python.org/3/library/stdtypes.html#bytes.fromhex)
    /// additionally skips embedded whitespace; this does not.
    ///
    /// # Throws
    ///
    /// - `baml.errors.InvalidArgument` if `hex` has an odd length or contains a
    ///   non-hex character.
    ///
    /// # Examples
    ///
    /// ```baml
    /// uint8array.from_hex("deadbeef")  // [222, 173, 190, 239]
    /// ```
    rust "std_core" function from_hex(hex: string) -> uint8array throws root.errors.InvalidArgument

    /// Encodes the bytes as a lowercase hexadecimal string, two characters per
    /// byte. Python's [`bytes.hex`](https://docs.python.org/3/library/stdtypes.html#bytes.hex).
    ///
    /// # Examples
    ///
    /// ```baml
    /// uint8array.from_hex("deadbeef").to_hex()  // "deadbeef"
    /// ```
    rust "std_core" function to_hex(self) -> string throws never

    /// Decodes a Base64-encoded string into bytes.
    ///
    /// Accepts both the standard (`+/`) and URL-safe (`-_`) alphabets, with or
    /// without padding.
    ///
    /// # Throws
    ///
    /// - `baml.errors.InvalidArgument` if `base64` is not valid Base64.
    ///
    /// # Examples
    ///
    /// ```baml
    /// uint8array.from_base64("aGVsbG8=")   // [104, 101, 108, 108, 111]  ("hello")
    /// ```
    rust "std_core" function from_base64(base64: string) -> uint8array
        throws root.errors.InvalidArgument

    /// Encodes the bytes as a standard Base64 string, with `=` padding. Python's
    /// [`base64.b64encode`](https://docs.python.org/3/library/base64.html#base64.b64encode).
    ///
    /// # Examples
    ///
    /// ```baml
    /// "hello".to_utf8().to_base64()   // "aGVsbG8="
    /// ```
    rust "std_core" function to_base64(self) -> string throws never

    implements root.ToString {
        /// Lossily decodes the bytes as UTF-8.
        ///
        /// Each invalid sequence becomes U+FFFD, the replacement character. Use
        /// `string.from_utf8` to reject malformed input instead.
        ///
        /// # Examples
        ///
        /// ```baml
        /// b"hello".to_string()  // "hello"
        /// b"".to_string()  // ""
        /// b"\x80".to_string()  // "�"
        /// ```
        function to_string(self) -> string throws never {
            self._to_string_impl()
        }
    }

    //baml:trust_me_bro
    function _to_string_impl(self) -> string throws never {
        `
            bb0: {
                _0 = heap.bytes_to_string(borrow _1);
                return;
            }
        `
    }

    function _eq(self, other: uint8array) -> bool throws never {
        own len = self.length();
        if (len != other.length()) {
            return false;
        }
        own i = 0;
        while (i < len) {
            if (self[i] != other[i]) {
                return false;
            }
            i += 1;
        }
        true
    }

    /// Removes every byte and returns them in a new `uint8array`, leaving
    /// `length() == 0`.
    //baml:trust_me_bro
    function take_all(mut self) -> uint8array throws never {
        `
            bb0: {
                _0 = heap.bytes_take_all(borrow mut _1);
                return;
            }
        `
    }

    /// Sorts the bytes in place, ascending.
    //baml:trust_me_bro
    function sort(mut self) -> null throws never {
        `
            bb0: {
                _0 = heap.bytes_sort(borrow mut _1);
                return;
            }
        `
    }
}
