/// Everything a TOML `Table` can hold.
///
/// TOML has no null, so every arm is a real value and there is no absent case
/// to narrow away — unlike `baml.json.json`. Tables nest as `Table`, arrays as
/// `Item[]`, and the scalars map onto the BAML primitives.
///
/// TOML's four datetime kinds map losslessly onto the `baml.time` types (see
/// BEP-021): offset datetime → `ZonedDateTime` (fixed offset), local datetime
/// → `PlainDateTime`, local date → `PlainDate`, local time → `PlainTime`. That
/// is why `Item` is its own type rather than a reuse of `baml.json.json`,
/// which would flatten all four to strings.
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

/// A TOML [table](https://toml.io/en/latest#table): a collection of key/value
/// pairs.
///
/// A parsed document is itself a `Table`. Nested tables — `[a.b]`, inline
/// `{ ... }`, and array-of-table entries — are `Table` values inside `items`.
///
/// ```baml
/// let config = baml.toml.Table.parse(source);
/// config.table("server").set("port", 3000);
/// config.table("server").set("enabled", true);
/// let text = config.to_string();
/// ```
class Table {
    mut items: map<string, Item>,
    _source: string?,
    /// (internal) Source keys for edited entries; null marks a newly inserted key.
    mut _renamed: map<string, string?>?,

    /// Creates an empty table. Values can also be edited directly through `items`.
    function new() -> Table throws never {
        Table { items: map {} }
    }

    /// Returns a value, or null when the key is absent.
    function get(self, key: string) -> Item? lends { self } throws never {
        lend self.items.get(key)
    }

    /// Sets any TOML value: scalars, datetimes, arrays, or nested tables.
    function set(mut self, key: string, own value: Item) -> void throws never {
        if (!self.items.has(key)) {
            if (self._renamed == null) {
                self._renamed = map {};
            }
            match (borrow mut self._renamed) {
                borrow mut renamed: map<string, string?> => {
                    renamed[key] = null;
                },
                null => {},
            }
        }
        self.items[key] = value;
    }

    /// Removes and returns a value, or null when the key is absent.
    function remove(mut self, key: string) -> Item? throws never {
        own removed = self.items.delete(key);
        if (self._renamed == null) {
            self._renamed = map {};
        }
        match (borrow mut self._renamed) {
            borrow mut renamed: map<string, string?> => {
                renamed.delete(key);
            },
            null => {},
        }
        removed
    }

    /// Returns a child table, creating it when absent. Throws if the existing
    /// value is not a table. Chain calls to work with nested configuration.
    function table(mut self, key: string) -> Table lends mut { mut self }
        throws root.errors.InvalidArgument
    {
        if (!self.items.has(key)) {
            self.set(key, own Table.new());
        }
        match (borrow mut self.items[key]) {
            borrow mut child: Table => {
                lend child
            },
            _ => throw root.errors.InvalidArgument {
                message: "Expected TOML table: " + key,
            },
        }
    }

    /// Renames a key together with its value and comments. Returns false when
    /// absent; throws if the destination already exists. Renaming to the same
    /// name is a no-op. No comments move implicitly when removing/adding keys.
    function rename(mut self, from: string, to: string) -> bool throws root.errors.InvalidArgument {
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
        own value = self.items.delete(from) ?? root.sys.panic("TOML key disappeared during rename");
        self.items[to] = value;
        if (self._renamed == null) {
            self._renamed = map {};
        }
        match (borrow mut self._renamed) {
            borrow mut renamed: map<string, string?> => {
                own original = if (renamed.has(from)) {
                    renamed.delete(from)
                } else {
                    from
                };
                renamed[to] = original;
            },
            null => {},
        }
        true
    }

    /// Serializes the table to TOML. For a parsed document, untouched values,
    /// comments, and formatting are preserved; changed values keep their key's
    /// comments. Edits through `items` and nested tables are included. Panics
    /// for cyclic values or datetimes outside TOML's supported range.
    /// Named timezones serialize as UTC because TOML stores offsets rather
    /// than zone identifiers. Fixed offsets must be whole minutes.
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
        /// Renders the table as a JSON object.
        ///
        /// Lossy in the same direction `Item` is rich: the `baml.time.*` arms
        /// render as strings, since JSON has no datetime type.
        function to_json(self) -> root.json.json throws root.json.SerializationError {
            root.json.from(self.items)
        }
    }
    implements root.FromJson {
        /// Converts a JSON object to a TOML table.
        ///
        /// Lossy: JSON `null` values are skipped, and datetime strings stay
        /// strings, since JSON has no datetime type to tell them apart by.
        ///
        /// Skipping nulls rather than rejecting them is what makes this the
        /// forgiving entry point; `item_from_json` throws on a bare `null`.
        function from_json(j: root.json.json) -> Self throws root.json.DecodeError {
            // Delegate to a concrete-`Table`-returning helper: matching the
            // recursive `map<string, baml.json.json>` pattern against the abstract
            // `Self` return type confuses arm-reachability analysis.
            table_from_json(j)
        }
    }

    /// Parses the text of a TOML file into a table.
    ///
    /// # Throws
    ///
    /// - `baml.toml.ParseError` if `s` is not valid TOML, or if a datetime
    ///   names a calendar date that does not exist. TOML integers are 64-bit,
    ///   like BAML's `int`, so every one of them is representable.
    //rust:allow_object_writes
    rust "std_toml" function parse(s: string) -> Table throws ParseError
}

/// Decodes a JSON object into a `Table`, skipping null values.
///
/// A `null` object value is dropped key and all — the key does not appear in
/// `items` — and nested objects are decoded the same way. A `null` inside an
/// *array* has no key to drop, so it throws: TOML arrays have no hole to put
/// it in.
///
/// The return type is a concrete `Table` so that arm-reachability over the
/// recursive `json` map pattern is analyzed without the abstract `Self` of
/// `Table`'s `baml.FromJson` impl.
///
/// # Throws
///
/// - `baml.json.DecodeError` if `j` is not a JSON object, or if a `null`
///   appears as an array element anywhere beneath it.
function table_from_json(j: root.json.json) -> Table throws root.json.DecodeError {
    match (j) {
        borrow m: map<string, root.json.json> => {
            own items: map<string, Item> = map {};
            for (own (key, entry_value) in m.entries()) {
                items[key] = match (entry_value) {
                    null => {
                        continue;
                    },
                    borrow item => item_from_json(item),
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

/// Converts a TOML item to a JSON value.
///
/// Lossy: TOML datetimes become JSON strings — `ZonedDateTime` as RFC 3339,
/// the `Plain*` types as zoneless ISO 8601. The conversion does not
/// round-trip, because `item_from_json` reads those strings back as strings.
///
/// # Throws
///
/// - `baml.json.SerializationError` if a datetime cannot be formatted: a year
///   outside the 4-digit range the ISO 8601 / RFC 3339 forms admit, or a
///   `ZonedDateTime` naming an IANA zone the host does not know.
function item_to_json(item: Item) -> root.json.json throws root.json.SerializationError {
    match (item) {
        borrow v: bool | int | float | string => v,
        borrow t: Table => t.to_json(),
        borrow arr: Item[] => arr.map((x) -> { item_to_json(x) }),
        borrow z: root.time.ZonedDateTime => z.to_json(),
        borrow pdt: root.time.PlainDateTime => pdt.to_json(),
        borrow pd: root.time.PlainDate => pd.to_json(),
        borrow pt: root.time.PlainTime => pt.to_json(),
    }
}

/// Converts a JSON value to a TOML item.
///
/// `Table.from_json` is usually the better entry point, since it skips nulls
/// instead of erroring on them. This inverts `item_to_json` only up to the
/// datetime loss noted there: a JSON string stays a `string`, never a
/// `baml.time` value.
///
/// # Throws
///
/// - `baml.json.DecodeError` if `json` is `null` or `bigint`, or if either
///   appears as an array element anywhere beneath it. Nulls in *object* values
///   are skipped by the `Table.from_json` this recurses through.
function item_from_json(json: root.json.json) -> Item throws root.json.DecodeError {
    match (json) {
        borrow v: bool | int | float | string => v,
        null => throw root.json.DecodeError {
            message: "TOML does not support null",
            path: "",
        },
        bigint => throw root.json.DecodeError {
            message: "TOML does not support bigint",
            path: "",
        },
        borrow m: map<string, root.json.json> => Table.from_json(m),
        borrow arr: root.json.json[] => arr.map((x) -> { item_from_json(x) }),
    }
}

/// TOML text that cannot be read as a `Table`.
///
/// Covers both syntax errors and values TOML admits but BAML cannot hold,
/// such as a datetime naming a date that does not exist. For a syntax error
/// `message` is the parser's own diagnostic, locating the offending span; for
/// an unrepresentable value it names the limit instead.
class ParseError {
    message: string,
}
