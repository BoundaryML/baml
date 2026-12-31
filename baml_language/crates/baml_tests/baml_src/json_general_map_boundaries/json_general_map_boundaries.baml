class KeyClass {
    id: int,
}

enum KeyEnum {
    Alpha,
    @sap.Alias(name = "beta_key")
    Beta,
    @sap.Skip
    Hidden,
}

test "primitive_maps_preserve_round_trip" {
    own empty_ints: map<int, string> = {};
    assert.equal(baml.json.stringify(empty_ints), "{}");
    own decoded_empty_ints = baml.json.decode<map<int, string>>("{}");
    assert.equal(decoded_empty_ints.length(), 0);

    own ints: map<int, string> = {};
    ints[1] = "one";
    ints[-7] = "neg";
    assert.equal(baml.json.stringify(ints), "{\"1\":\"one\",\"-7\":\"neg\"}");
    own ints_dec = baml.json.decode<map<int, string>>("{\"1\":\"one\",\"-7\":\"neg\"}");
    assert.equal(ints_dec[1], "one");
    assert.equal(ints_dec[-7], "neg");
    own ints_to = baml.json.to<map<int, string>>(baml.json.parse("{\"42\":\"ok\"}"));
    assert.equal(ints_to[42], "ok");

    own bigs: map<bigint, string> = {};
    bigs[900719925474099312345n] = "huge";
    assert.equal(
        baml.json.stringify(bigs),
        "{\"900719925474099312345\":\"huge\"}",
    );
    own bigs_dec = baml.json.decode<map<bigint, string>>("{\"900719925474099312345\":\"huge\"}");
    assert.equal(bigs_dec[900719925474099312345n], "huge");

    own bools: map<bool, string> = {};
    bools[true] = "yes";
    bools[false] = "no";
    assert.equal(
        baml.json.stringify(bools),
        "{\"true\":\"yes\",\"false\":\"no\"}",
    );
    own bools_dec = baml.json.decode<map<bool, string>>("{\"true\":\"yes\",\"false\":\"no\"}");
    assert.equal(bools_dec[true], "yes");
    assert.equal(bools_dec[false], "no");

    own lit_ints = baml.json.decode<map<1 | 2, string>>("{\"1\":\"a\",\"2\":\"b\"}");
    assert.equal(lit_ints[1], "a");
    assert.equal(lit_ints[2], "b");
    assert.equal(baml.json.stringify(lit_ints), "{\"1\":\"a\",\"2\":\"b\"}");

    own enums: map<KeyEnum, string> = {};
    enums[KeyEnum.Alpha] = "first";
    enums[KeyEnum.Beta] = "second";
    assert.equal(
        baml.json.stringify(enums),
        "{\"Alpha\":\"first\",\"Beta\":\"second\"}",
    );
    assert.equal(
        baml.json.stringify(enums, naming = baml.json.Naming.Aliased),
        "{\"Alpha\":\"first\",\"beta_key\":\"second\"}",
    );
    own enums_dec = baml.json.decode<map<KeyEnum, string>>(
        "{\"Alpha\":\"first\",\"beta_key\":\"second\"}",
        naming = baml.json.Naming.Aliased,
    );
    assert.equal(enums_dec[KeyEnum.Alpha], "first");
    assert.equal(enums_dec[KeyEnum.Beta], "second");
}

test "primitive_map_decode_rejects_invalid_keys" {
    {
        baml.json.decode<map<int, string>>("{\"abc\":\"one\"}");
        baml.sys.panic("expected invalid int key rejection")
    } catch (e) {
        own _: baml.json.DecodeError => {},
    }
    {
        baml.json.decode<map<bool, string>>("{\"maybe\":\"one\"}");
        baml.sys.panic("expected invalid bool key rejection")
    } catch (e) {
        own _: baml.json.DecodeError => {},
    }
    {
        baml.json.decode<map<1 | 2, string>>("{\"3\":\"bad\"}");
        baml.sys.panic("expected invalid int literal key rejection")
    } catch (e) {
        own _: baml.json.DecodeError => {},
    }
}

test "encode_rejects_unsupported_map_keys" {
    {
        own values: map<float, string> = {};
        values[1.5] = "one";
        baml.json.stringify(values);
        baml.sys.panic("expected float map serialization rejection")
    } catch (e) {
        own err: baml.json.SerializationError => {
            assert.equal(err.reason, "map_key");
        },
    }
    {
        own values: map<KeyClass, string> = {};
        values[KeyClass { id: 1 }] = "one";
        baml.json.stringify(values);
        baml.sys.panic("expected class map serialization rejection")
    } catch (e) {
        own err: baml.json.SerializationError => {
            assert.equal(err.reason, "map_key");
        },
    }
    {
        own values: map<int[], string> = {};
        values[[1]] = "one";
        baml.json.stringify(values);
        baml.sys.panic("expected array map serialization rejection")
    } catch (e) {
        own err: baml.json.SerializationError => {
            assert.equal(err.reason, "map_key");
        },
    }
}

test "encode_rejects_empty_unsupported_map_keys" {
    {
        own values: map<float, string> = {};
        baml.json.stringify(values);
        baml.sys.panic("expected empty float map serialization rejection")
    } catch (e) {
        own err: baml.json.SerializationError => {
            assert.equal(err.reason, "map_key");
        },
    }
    {
        own values: map<KeyClass, string> = {};
        baml.json.stringify(values);
        baml.sys.panic("expected empty class map serialization rejection")
    } catch (e) {
        own err: baml.json.SerializationError => {
            assert.equal(err.reason, "map_key");
        },
    }
}

test "decode_rejects_unsupported_map_keys" {
    {
        baml.json.decode<map<float, string>>("{}");
        baml.sys.panic("expected float map decode rejection")
    } catch (e) {
        own _: baml.json.DecodeError => {},
    }
    {
        baml.json.decode<map<KeyClass, string>>("{}");
        baml.sys.panic("expected class map decode rejection")
    } catch (e) {
        own _: baml.json.DecodeError => {},
    }
    {
        baml.json.decode<map<int[], string>>("{}");
        baml.sys.panic("expected array map decode rejection")
    } catch (e) {
        own _: baml.json.DecodeError => {},
    }
}

test "driver_decode_rejects_unsupported_map_keys" {
    {
        baml.json.to<map<float, string>>(baml.json.parse("{\"1.5\":\"one\"}"));
        baml.sys.panic("expected float map to() rejection")
    } catch (e) {
        own _: baml.json.DecodeError => {},
    }
    {
        baml.json.to<map<float, string>>(baml.json.parse("{}"));
        baml.sys.panic("expected empty float map to() rejection")
    } catch (e) {
        own _: baml.json.DecodeError => {},
    }
}

class CustomMapEncoding {
    values: map<float, string>,
    implements baml.ToJson {
        function to_json(self) -> baml.json.json {
            "custom"
        }
    }
}

test "override_precedes_structural_map_rejection" {
    own values: map<float, string> = {};
    values[1.5] = "one";
    own wrapped = CustomMapEncoding { values: values };
    assert.equal(baml.json.stringify(wrapped), "\"custom\"");
    assert.equal(
        baml.json.stringify({ "nested": wrapped }),
        "{\"nested\":\"custom\"}",
    );
}

test "string_maps_preserve_round_trip" {
    own values: map<string, int> = baml.json.decode<map<string, int>>("{\"one\":1}");
    assert.equal(values["one"], 1);
    assert.equal(baml.json.stringify(values), "{\"one\":1}");
}

type StringKeys = "a" | "b";

type RecursiveMap = int | RecursiveMap[] | map<string, RecursiveMap> | map<float, RecursiveMap>;

class RecursiveMapRow {
    data: RecursiveMap,
}

test "recursive_alias_markdown_fallback_rejects_unsupported_maps" {
    own values: map<float, RecursiveMap> = {};
    values[1.5] = 2;
    own children: RecursiveMap[] = [values];
    own nested: map<string, RecursiveMap> = {};
    nested["children"] = children;
    own rendered = baml.csv.to_markdown<RecursiveMapRow>([RecursiveMapRow { data: nested }]);
    assert.contains(rendered, "<unrepresentable>");
}

test "recursive_alias_rejects_unsupported_maps" {
    own values: map<float, RecursiveMap> = {};
    values[1.5] = 2;
    own children: RecursiveMap[] = [values];
    own nested: map<string, RecursiveMap> = {};
    nested["children"] = children;
    {
        baml.json.stringify(nested);
        baml.sys.panic("expected recursive map rejection")
    } catch (e) {
        own err: baml.json.SerializationError => {
            assert.equal(err.reason, "map_key");
        },
    }
}

test "recursive_alias_rejects_empty_unsupported_maps" {
    own values: map<float, RecursiveMap> = {};
    own nested: RecursiveMap = [values];
    {
        baml.json.stringify(nested);
        baml.sys.panic("expected empty recursive map rejection")
    } catch (e) {
        own err: baml.json.SerializationError => {
            assert.equal(err.reason, "map_key");
        },
    }
}

test "recursive_alias_string_maps_preserve_nested_json" {
    own leaf: map<string, RecursiveMap> = {};
    leaf["value"] = 2;
    own children: RecursiveMap[] = [1, leaf];
    own nested: map<string, RecursiveMap> = {};
    nested["children"] = children;
    own encoded = baml.json.stringify(nested);
    assert.equal(encoded, "{\"children\":[1,{\"value\":2}]}");
    own rendered = baml.csv.to_markdown<RecursiveMapRow>([RecursiveMapRow { data: nested }]);
    assert.contains(rendered, encoded);
    own json = baml.json.parse(encoded);
    assert.equal(baml.json.stringify(json), encoded);
    assert.equal(
        baml.json.stringify(baml.json.field(json, "children")),
        "[1,{\"value\":2}]",
    );
}

test "encode_accepts_declared_string_subtypes" {
    own values: map<StringKeys, int> = {};
    assert.equal(baml.json.stringify(values), "{}");
    values["a"] = 1;
    values["b"] = 2;
    assert.equal(baml.json.stringify(values), "{\"a\":1,\"b\":2}");
}

test "string_subtype_maps_preserve_round_trip" {
    own literal = baml.json.decode<map<"a", int>>("{\"a\":1}");
    assert.equal(baml.json.stringify(literal), "{\"a\":1}");
    own union = baml.json.decode<map<"a" | "b", int>>("{\"a\":1,\"b\":2}");
    assert.equal(baml.json.stringify(union), "{\"a\":1,\"b\":2}");
    own alias = baml.json.to<map<StringKeys, int>>(baml.json.parse("{\"a\":1,\"b\":2}"));
    assert.equal(alias["b"], 2);
    assert.equal(baml.json.stringify(alias), "{\"a\":1,\"b\":2}");
}

test "string_subtype_decode_validates_keys" {
    {
        baml.json.decode<map<StringKeys, int>>("{\"c\":1}");
        baml.sys.panic("expected key rejection")
    } catch (e) {
        own err: baml.json.DecodeError => {
            assert.contains(err.message, "key type");
        },
    }
    {
        baml.json.to<map<"a", int>>(baml.json.parse("{\"b\":1}"));
        baml.sys.panic("expected key rejection")
    } catch (e) {
        own err: baml.json.DecodeError => {
            assert.contains(err.message, "key type");
        },
    }
}
