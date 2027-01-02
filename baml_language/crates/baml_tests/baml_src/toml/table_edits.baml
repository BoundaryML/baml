// `baml.toml.Table` edits and format-preserving serialization: what an edit
// changes, and that everything it does not touch (comments, spellings, key
// order) comes back byte for byte.

// ── Unchanged text survives edits ───────────────────────────────────────────

function edit_zero_offset_spellings() -> string {
    own table = baml.toml.Table.parse(
        "z = 1979-05-27T07:32:00Z # UTC\nplus = 1979-05-27T07:32:00+00:00 # keep offset\nminus = 1979-05-27T07:32:00-00:00\nedit = 1 # edit this\n",
    );
    table.set("edit", 2);
    table.to_string()
}

test "zero_offset_spellings_survive_unrelated_edits" {
    assert.equal(
        edit_zero_offset_spellings(),
        "z = 1979-05-27T07:32:00Z # UTC\nplus = 1979-05-27T07:32:00+00:00 # keep offset\nminus = 1979-05-27T07:32:00-00:00\nedit = 2 # edit this\n",
    )
}

function edit_unchanged_source() -> string {
    "# leading\n\"a.b\" = 'literal'\nnums = [\n  0x10, # hex\n  2,\n]\ninline = { count=1, flag = true } # inline\nwhen = 1979-05-27 07:32:00Z\n[[servers]] # first\nport = 8080\n[[servers]]\nport = 9000\n# trailing\n"
}

test "unchanged_document_roundtrips_exactly" {
    assert.equal(
        baml.toml.Table.parse(edit_unchanged_source()).to_string(),
        edit_unchanged_source(),
    )
}

test "missing_key_reads_as_null" {
    assert.equal(
        baml.toml.Table.parse(edit_unchanged_source()).get("missing"),
        null,
    )
}

// ── Setting every TOML type ─────────────────────────────────────────────────

function edit_every_toml_type() -> baml.toml.Table {
    own doc = baml.toml.Table.parse(
        "# config\nname = 'app' # unchanged\ncount = 0x10 # workers\nratio = 1.0\nready = false\n[service] # settings\nport = 8080\n",
    );
    doc.items["count"] = 32;
    doc.set("ratio", 2.5);
    doc.set("ready", true);
    own values: baml.toml.Item[] = ["a", 2, false];
    doc.set("values", own values);
    doc.set("day", baml.time.PlainDate.parse("2026-10-03"));
    doc.set("time", baml.time.PlainTime.parse("12:30:00.123"));
    doc.set(
        "local",
        baml.time.PlainDateTime.parse("2026-10-03T12:30:00"),
    );
    doc.set(
        "offset",
        baml.time.ZonedDateTime.parse("2026-10-03T12:30:00-07:00"),
    );
    doc.table("service").set("port", 9000);
    doc
}

test "edits_accept_every_toml_type_and_keep_comments" {
    own text = edit_every_toml_type().to_string();
    assert.contains(text, "# config");
    assert.contains(text, "name = 'app' # unchanged");
    assert.contains(text, "count = 32 # workers");
    assert.contains(text, "ratio = 2.5");
    assert.contains(text, "ready = true");
    assert.contains(text, "values = [\"a\", 2, false]");
    assert.contains(text, "day = 2026-10-03");
    assert.contains(text, "time = 12:30:00.123");
    assert.contains(text, "local = 2026-10-03T12:30:00");
    assert.contains(text, "offset = 2026-10-03T12:30:00-07:00");
    assert.contains(text, "[service] # settings");
    assert.contains(text, "port = 9000")
}

test "edits_of_every_toml_type_reparse" {
    own parsed = baml.toml.Table.parse(edit_every_toml_type().to_string());
    assert.equal(parsed.get("count"), 32);
    assert.equal(parsed.table("service").get("port"), 9000)
}

// ── Nested arrays, inline tables and arrays of tables ───────────────────────

function edit_nested_array_and_inline() -> string {
    own doc = baml.toml.Table.parse(
        "nums = [\n  1, # first\n  2, # second\n]\ninline = { count=1, flag = true } # inline\n[[servers]] # server\nport = 8080 # port\n",
    );
    match (borrow mut doc.items["nums"]) {
        borrow mut values: baml.toml.Item[] => {
            values[1] = 3;
        },
        _ => baml.sys.panic("array missing"),
    };
    doc.table("inline").set("flag", false);
    doc.table("inline").table("nested").set("count", 7);
    match (borrow mut doc.items["servers"]) {
        borrow mut servers: baml.toml.Item[] => {
            match (borrow mut servers[0]) {
                borrow mut server: baml.toml.Table => {
                    server.set("port", 9000);
                },
                _ => baml.sys.panic("server missing"),
            };
        },
        _ => baml.sys.panic("servers missing"),
    };
    doc.to_string()
}

test "nested_array_and_inline_edits_keep_comments" {
    own text = edit_nested_array_and_inline();
    assert.contains(text, "1, # first");
    assert.contains(text, "3, # second");
    assert.contains(text, "flag = false");
    assert.contains(text, "nested = { count = 7 }");
    assert.contains(text, "# inline");
    assert.contains(text, "[[servers]] # server");
    assert.contains(text, "port = 9000 # port")
}

test "nested_inline_table_edit_reparses" {
    own parsed = baml.toml.Table.parse(edit_nested_array_and_inline());
    assert.equal(parsed.table("inline").table("nested").get("count"), 7)
}

function edit_empty_arrays_of_tables() -> baml.toml.Table {
    own doc = baml.toml.Table.parse(
        "[[servers]]\nport = 8080\n[[cluster.nodes]]\nname = 'primary'\n",
    );
    own empty_servers: baml.toml.Item[] = [];
    own empty_nodes: baml.toml.Item[] = [];
    doc.set("servers", own empty_servers);
    doc.table("cluster").set("nodes", own empty_nodes);
    baml.toml.Table.parse(doc.to_string())
}

function edit_item_array_length(item: baml.toml.Item?) -> int {
    match (item) {
        borrow values: baml.toml.Item[] => values.length(),
        _ => -1,
    }
}

test "empty_arrays_of_tables_keep_their_keys" {
    assert.equal(
        edit_item_array_length(edit_empty_arrays_of_tables().get("servers")),
        0,
    );
    assert.equal(
        edit_item_array_length(edit_empty_arrays_of_tables().table("cluster").get("nodes")),
        0,
    )
}

// ── Creating, removing and renaming keys ────────────────────────────────────

function edit_toolchain_doc() -> baml.toml.Table {
    baml.toml.Table.parse("[toolchain]\nversion = 'old' # selector\nextra = true\n")
}

test "removing_or_renaming_an_absent_key_does_nothing" {
    own doc = edit_toolchain_doc();
    borrow mut toolchain = doc.table("toolchain");
    assert.equal(toolchain.remove("absent"), null);
    assert.is_true(!toolchain.rename("absent", "other"))
}

function edit_renamed_toolchain() -> baml.toml.Table {
    own doc = edit_toolchain_doc();
    {
        borrow mut toolchain = doc.table("toolchain");
        if (!toolchain.rename("version", "channel") || !toolchain.rename("channel", "path")) {
            baml.sys.panic("rename of a present key reported failure");
        }
        toolchain.set("path", "./cli");
    }
    doc.table("new").table("nested").set("count", 3);
    doc
}

test "renamed_key_keeps_its_comment_and_frees_the_old_name" {
    own doc = edit_renamed_toolchain();
    assert.equal(doc.table("toolchain").get("version"), null);
    assert.contains(doc.to_string(), "path = \"./cli\" # selector")
}

test "table_creates_missing_nested_tables" {
    own parsed = baml.toml.Table.parse(edit_renamed_toolchain().to_string());
    assert.equal(parsed.table("new").table("nested").get("count"), 3)
}

test "new_table_serializes_empty" {
    assert.equal(baml.toml.Table.new().to_string(), "")
}

function edit_rename_onto_existing_key() -> bool {
    own doc = baml.toml.Table.parse("a = 1\nb = 2\n");
    {
        doc.rename("a", "b");
        false
    } catch (e) {
        baml.errors.InvalidArgument => doc.get("a") == 1 && doc.get("b") == 2,
    }
}

test "rename_onto_an_existing_key_throws_and_changes_nothing" {
    assert.is_true(edit_rename_onto_existing_key())
}

function edit_table_of_a_scalar() -> bool {
    own doc = baml.toml.Table.parse("a = 1\nb = 2\n");
    {
        doc.table("a");
        false
    } catch (e) {
        baml.errors.InvalidArgument => doc.get("a") == 1 && doc.get("b") == 2,
    }
}

test "table_of_a_scalar_key_throws_and_changes_nothing" {
    assert.is_true(edit_table_of_a_scalar())
}

function edit_serialize_cycle_rejected() -> void throws never {
    own _ = reflect.Package._compile(
        { "main.baml": `
            function bad() -> string {
                own cycle = baml.toml.Table.new();
                cycle.set("self", own cycle);
                cycle.to_string()
            }
        ` },
        {},
        {},
    ) catch (err) {
        reflect.errors.CompilationError => {
            assert.is_true(err.diagnostics.length() > 0);
            for (borrow d in err.diagnostics) {
                if (d.code == "E0215") {
                    return;
                }
            }
            baml.sys.panic("expected E0215 for cyclic TOML table")
        },
    };
    baml.sys.panic("expected cyclic TOML table to fail compilation")
}

test "serializing_a_cyclic_table_panics" {
    edit_serialize_cycle_rejected()
}

// ── Comments follow values, never names ─────────────────────────────────────

function edit_swapped_keys() -> string {
    own doc = baml.toml.Table.parse("a = 1 # first\nb = 2 # second\n");
    doc.rename("a", "temporary");
    doc.rename("b", "a");
    doc.rename("temporary", "b");
    doc.to_string()
}

test "key_swaps_keep_each_values_comment" {
    assert.contains(edit_swapped_keys(), "a = 2 # second");
    assert.contains(edit_swapped_keys(), "b = 1 # first")
}

function edit_rename_back_and_forth() -> string {
    own identity = baml.toml.Table.parse("\"quoted\" = 'value' # unchanged\nother = 0x10\n");
    identity.rename("quoted", "temporary");
    identity.rename("temporary", "quoted");
    identity.to_string()
}

test "renaming_a_key_back_restores_the_source" {
    assert.equal(
        edit_rename_back_and_forth(),
        "\"quoted\" = 'value' # unchanged\nother = 0x10\n",
    )
}

function edit_remove_renamed_then_reintroduce() -> string {
    own doc = baml.toml.Table.parse("old = 1 # removed\nkeep = 2 # retained\n");
    doc.rename("old", "new");
    if (doc.remove("new") != 1) {
        baml.sys.panic("remove did not return the renamed value");
    }
    doc.set("new", 9);
    doc.to_string()
}

test "removed_renamed_key_does_not_donate_comments_to_a_new_key" {
    assert.is_true(
        !edit_remove_renamed_then_reintroduce().includes("# removed"),
    );
    assert.contains(
        edit_remove_renamed_then_reintroduce(),
        "keep = 2 # retained",
    );
    assert.equal(
        baml.toml.Table.parse(edit_remove_renamed_then_reintroduce()).get("new"),
        9,
    )
}

function edit_remove_then_set() -> string {
    own doc = baml.toml.Table.parse("key = 1 # removed\n");
    doc.remove("key");
    doc.set("key", 2);
    doc.to_string()
}

test "a_removed_then_set_key_has_no_old_comment" {
    assert.is_true(!edit_remove_then_set().includes("# removed"));
    assert.equal(baml.toml.Table.parse(edit_remove_then_set()).get("key"), 2)
}

function edit_rename_chain() -> string {
    own doc = baml.toml.Table.parse("a = 1 # original\n");
    doc.rename("a", "b");
    doc.set("a", 2);
    doc.rename("a", "c");
    doc.rename("b", "d");
    doc.to_string()
}

test "a_reused_name_does_not_take_the_old_keys_comment" {
    assert.contains(edit_rename_chain(), "d = 1 # original");
    assert.equal(baml.toml.Table.parse(edit_rename_chain()).get("c"), 2)
}

function edit_remove_then_recreate_table() -> string {
    own doc = baml.toml.Table.parse("[server] # removed table\nport = 8080 # removed port\n");
    doc.remove("server");
    doc.table("server").set("port", 9090);
    doc.to_string()
}

test "a_removed_then_recreated_table_has_no_old_comments" {
    assert.is_true(!edit_remove_then_recreate_table().includes("# removed"));
    assert.equal(
        baml.toml.Table.parse(edit_remove_then_recreate_table())
            .table("server")
            .get("port"),
        9090,
    )
}

// ── JSON conversion ─────────────────────────────────────────────────────────

// `Table.from_json` drops null entries: TOML has no null.
function edit_from_json_round_trip() -> string {
    own j: baml.json.json = baml.json.parse("{\"a\":1,\"b\":null,\"c\":{\"d\":\"x\"}}");
    baml.json.stringify(baml.toml.Table.from_json(j).to_json())
}

test "from_json_skips_null" {
    assert.equal(edit_from_json_round_trip(), "{\"a\":1,\"c\":{\"d\":\"x\"}}")
}
