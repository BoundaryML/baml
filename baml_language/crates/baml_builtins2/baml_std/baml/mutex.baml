// ownership: checked

/// A value that several tasks may change, one at a time.
///
/// Everyone who can look at a `Mutex` can lock it. `lock` lends what is inside,
/// and the lock opens when that loan ends: at a `drop`, at the end of the block
/// or the statement, and also after an error or a cancel.
///
/// ```baml
/// own sold = baml.Mutex.new(0);
/// scope {
///     spawn { borrow mut count = sold.lock(); count += 1; };
///     spawn { borrow mut count = sold.lock(); count += 1; };
/// }
/// ```
///
/// `clone` makes another handle to the same value. The value ends with the last
/// handle.
class Mutex<T> {
    _shared: root.sync._Shared<T>,

    function new(own value: T) -> Mutex<T> throws never {
        Mutex<T> {
            _shared: root.sync._Shared<T> {
                inside: root.sync._place_of<T>(own value),
                handles: root.sync._place_of<int>(1),
                holder: null,
            },
        }
    }

    /// Waits until nobody else has the lock, and lends what is inside.
    ///
    /// Waiting is a cancellation checkpoint; taking a free lock is not.
    ///
    /// # Throws
    ///
    /// A `UserPanic` if this task has the lock already.
    function lock(self) -> T lends mut { self } throws never {
        own shared = root.sys._share(self._shared);
        own me = root.spawn.TaskId.current();
        // Only this task writes its own id here, so nobody can change a match.
        if (shared.holder == me) {
            root.sys.panic("this task has locked this `Mutex` already");
        }
        own value = root.sync._take<T>(shared.inside);
        shared.holder = me;
        defer {
            shared.holder = null;
            root.sync._put<T>(shared.inside, own value);
        }
        lend value;
    }

    implements Clone {
        function clone(self) -> Self throws never {
            own handles = root.sync._take<int>(self._shared.handles);
            root.sync._put<int>(self._shared.handles, handles + 1);
            Mutex<T> {
                _shared: root.sys._share(self._shared),
            }
        }
    }

    implements Drop {
        function drop(last self) -> void throws never {
            own handles = root.sync._take<int>(self._shared.handles) - 1;
            root.sync._put<int>(self._shared.handles, handles);
            if (handles == 0) {
                own _ = root.sync._take<T>(self._shared.inside);
            }
        }
    }
}
