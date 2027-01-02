/// A common interface for writing bytes to a destination.
///
/// Callers can also write UTF-8-encoded strings via the `write` method.
///
/// Implementors are expected to provide a `write_some` method that attempts to write up to `limit` bytes to the destination.
///
/// Based on Rust's [`Write`](https://doc.rust-lang.org/std/io/trait.Write.html) trait
/// and JavaScript's [`WritableStream`](https://developer.mozilla.org/en-US/docs/Web/API/WritableStream).
interface Write {
    /// Attempt one write of `data` and return the number of bytes accepted.
    /// A partial write is successful.
    function write_some(self, data: uint8array) -> int throws root.errors.Io;

    /// Write all of `data` to the destination.
    /// Strings are encoded as UTF-8.
    /// Returns the number of bytes written.
    ///
    /// Like Rust's `write_all`, this does not flush: it is a loop over
    /// `write_some`, and pushing buffered bytes onward stays the caller's
    /// separate `flush`. Implementors are expected to make `write_some` report
    /// its own failures rather than defer them.
    function write(self, data: string | uint8array) -> int throws root.errors.Io {
        own converted = match (data) {
            borrow text: string => text.to_utf8(),
            uint8array => b"",
        };
        borrow initial: uint8array = match (data) {
            string => converted,
            borrow bytes: uint8array => bytes,
        };
        own total = initial.length();
        own offset = 0;

        while (offset < total) {
            own written = if (offset == 0) {
                self.write_some(initial)
            } else {
                self.write_some(initial.slice(offset, total))
            };
            if (written <= 0 || written > total - offset) {
                throw root.errors.Io {
                    message: "writer made invalid progress",
                };
            }
            offset += written;
        }

        total
    }

    /// Push data buffered by this writer toward its destination.
    function flush(self) -> void throws root.errors.Io;
}
