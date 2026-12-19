type Item = Table
    | Item[]
    | bool
    | int
    | float
    | string
    | root.time.ZonedDateTime
    | root.time.PlainDateTime
    | root.time.PlainDate
    | root.time.PlainTime;

class Table {
    items: map<string, Item>,
    _source: string?,
    _renamed: map<string, string?>?,

    function new() -> Table throws never {
        Table { items: map {} }
    }

    function get(self, key: string) -> Item? throws never {
        self.items.get(key)
    }

    function set(self, key: string, value: Item) -> void throws never {
        if (!self.items.has(key)) {
            let renamed: map<string, string?> = self._renamed ?? map {};
            renamed[key] = null;
            self._renamed = renamed;
        }
        self.items[key] = value;
    }

    function remove(self, key: string) -> Item? throws never {
        let removed = self.items.delete(key);
        let renamed: map<string, string?> = self._renamed ?? map {};
        renamed.delete(key);
        self._renamed = renamed;
        removed
    }

    function table(self, key: string) -> Table throws root.errors.InvalidArgument {
        match (self.items.get(key)) {
            let child: Table => child,
            null => {
                let child = Table.new();
                self.set(key, child);
                child
            },
            _ => throw root.errors.InvalidArgument {
                message: "Expected TOML table: " + key,
            },
        }
    }

    function rename(self, from: string, to: string) -> bool throws root.errors.InvalidArgument {
        if (!self.items.has(from)) {
            return false;
        }
        if (from == to) {
            return true;
        }
        if (self.items.has(to)) {
            throw root.errors.InvalidArgument {
                message: "TOML key already exists: " + to,
            };
        }
        let value = self.items.delete(from) ?? root.sys.panic("TOML key disappeared during rename");
        self.items[to] = value;
        let renamed: map<string, string?> = self._renamed ?? map {};
        let original = if (renamed.has(from)) {
            renamed.delete(from)
        } else {
            from
        };
        renamed[to] = original;
        self._renamed = renamed;
        true
    }

    implements root.ToString {
        function to_string(self) -> string throws never {
            self._to_string_impl() catch (e) {
                root.errors.InvalidArgument { message } => {
                    root.sys.panic("TOML serialization: " + message)
                },
            }
        }
    }

    //rust:allow_object_writes
    rust "std_toml" function _to_string_impl(self) -> string throws root.errors.InvalidArgument

    implements root.ToJson {
        function to_json(self) -> root.json.json throws root.json.SerializationError {
            root.json.from(self.items)
        }
    }
    implements root.FromJson {
        function from_json(j: root.json.json) -> Self throws root.json.DecodeError {
            table_from_json(j)
        }
    }

    //rust:allow_object_writes
    rust "std_toml" function parse(s: string) -> Table throws ParseError
}

function table_from_json(j: root.json.json) -> Table throws root.json.DecodeError {
    match (j) {
        map<string, root.json.json> => {
            let items: map<string, Item> = map {};
            for (let (let key, let entry_value) in j.entries()) {
                items[key] = match (entry_value) {
                    null => {
                        continue;
                    },
                    let item => item_from_json(item),
                };
            }
            Table { items: items }
        },
        _ => throw root.json.DecodeError {
            message: "expected map",
            path: "",
        },
    }
}

function item_to_json(item: Item) -> root.json.json throws root.json.SerializationError {
    match (item) {
        bool | int | float | string => item,
        Table => item.to_json(),
        Item[] => item.map(item_to_json),
        root.time.ZonedDateTime => item.to_json(),
        root.time.PlainDateTime => item.to_json(),
        root.time.PlainDate => item.to_json(),
        root.time.PlainTime => item.to_json(),
    }
}

function item_from_json(json: root.json.json) -> Item throws root.json.DecodeError {
    match (json) {
        bool | int | float | string => json,
        null => throw root.json.DecodeError {
            message: "TOML does not support null",
            path: "",
        },
        bigint => throw root.json.DecodeError {
            message: "TOML does not support bigint",
            path: "",
        },
        map<string, root.json.json> => Table.from_json(json),
        root.json.json[] => json.map(item_from_json),
    }
}

class ParseError {
    message: string,
}
