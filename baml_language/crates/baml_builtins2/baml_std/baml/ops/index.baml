interface Index<Idx> requires root.Concrete {
    type Output;
    function index(self, idx: Idx) -> Self.Output throws never;
}

implement<T> Index<int> for T[] {
    type Output = T;
    function index(self, idx: int) -> T throws never {
        self[idx]
    }
}

implement<K, V> Index<K> for map<K, V> {
    type Output = V;
    function index(self, idx: K) -> V throws never {
        self[idx]
    }
}

implement Index<int> for uint8array {
    type Output = int;
    function index(self, idx: int) -> int throws never {
        self[idx]
    }
}
