interface Write {
    function write_some(self, data: uint8array) -> int throws root.errors.Io;

    function write(self, data: string | uint8array) -> int throws root.errors.Io {
        let remaining = match (data) {
            let text: string => text.to_utf8(),
            let bytes: uint8array => bytes,
        };
        let total = remaining.length();

        while (remaining.length() > 0) {
            let written = self.write_some(remaining);
            if (written <= 0 || written > remaining.length()) {
                throw root.errors.Io {
                    message: "writer made invalid progress",
                };
            }
            remaining = remaining.slice(written, remaining.length());
        }

        total
    }

    function flush(self) -> void throws root.errors.Io;
}
