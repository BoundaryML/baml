interface Read {
    function read(self, limit: int) -> uint8array? throws root.errors.Io;

    function bytes(self) -> uint8array throws root.errors.Io {
        let result = b"";
        while let chunk: uint8array = self.read(65536) {
            result = result.concat(chunk);
        }
        result
    }

    function text(self) -> string throws root.errors.Io | root.errors.ParseError {
        let data = self.bytes();
        string.from_utf8(data) catch (e) {
            root.errors.InvalidArgument => {
                throw root.errors.ParseError {
                    message: "invalid utf-8",
                };
            },
        }
    }
}
