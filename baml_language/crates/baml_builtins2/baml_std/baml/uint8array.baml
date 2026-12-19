class Uint8Array {
    //baml:trust_me_bro
    function length(self) -> int throws never {
        `
            bb0: {
                _0 = len(_1);
                return;
            }
        `
    }

    function at(self, index: int) -> int? throws never {
        let len = self.length();
        let i = if (index < 0) { len + index } else { index };
        if (i < 0 || i >= len) {
            null
        } else {
            self[i]
        }
    }

    //baml:trust_me_bro
    function concat(self, other: uint8array) -> uint8array throws never {
        `
            bb0: {
                _0 = heap.bytes_concat(copy _1, copy _2);
                return;
            }
        `
    }

    function includes(self, item: int) -> bool throws never {
        self.index_of(item) != null
    }

    function index_of(self, item: int) -> int? throws never {
        if (item < 0 || item > 255) {
            return null;
        }
        let len = self.length();
        let i = 0;
        while (i < len) {
            if (self[i] == item) {
                return i;
            }
            i += 1;
        }
        null
    }

    function reverse(self) -> uint8array throws never {
        let len = self.length();
        let out = uint8array.zeroes(len) catch (e) {
            _ => b"",
        };
        let i = 0;
        while (i < len) {
            out[i] = self[len - 1 - i];
            i += 1;
        }
        out
    }

    //baml:trust_me_bro
    function slice(self, start: int, end: int) -> uint8array throws never {
        `
            bb0: {
                _0 = heap.bytes_slice(copy _1, copy _2, copy _3);
                return;
            }
        `
    }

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

    function from_array(array: int[]) -> uint8array throws root.errors.InvalidArgument {
        let len = array.length();
        let out = uint8array.zeroes(len);
        let i = 0;
        while (i < len) {
            let n = array[i];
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

    function to_array(self) -> int[] throws never {
        let len = self.length();
        let out: int[] = [];
        let i = 0;
        while (i < len) {
            out.push(self[i]);
            i += 1;
        }
        out
    }

    rust "std_core" function from_hex(hex: string) -> uint8array throws root.errors.InvalidArgument

    rust "std_core" function to_hex(self) -> string throws never

    rust "std_core" function from_base64(base64: string) -> uint8array
        throws root.errors.InvalidArgument

    rust "std_core" function to_base64(self) -> string throws never

    implements root.ToString {
        function to_string(self) -> string throws never {
            self._to_string_impl()
        }
    }

    //baml:trust_me_bro
    function _to_string_impl(self) -> string throws never {
        `
            bb0: {
                _0 = heap.bytes_to_string(copy _1);
                return;
            }
        `
    }

    function _eq(self, other: uint8array) -> bool throws never {
        let len = self.length();
        if (len != other.length()) {
            return false;
        }
        let i = 0;
        while (i < len) {
            if (self[i] != other[i]) {
                return false;
            }
            i += 1;
        }
        true
    }

    //baml:trust_me_bro
    function sort(self) -> null throws never {
        `
            bb0: {
                _0 = heap.bytes_sort(copy _1);
                return;
            }
        `
    }
}
