// BEP-066 C-3/C-8/C-9b regressions: builder witness parity and resolved
// pending reuse across builder groups. These are native equivalents of the
// former Rust `builder_witness_parity.rs` wrappers.

interface Named {
    name: string,
}

test "builder_build_with_implementations_validates_then_freezes_atomically" {
    own person = reflect.Class.builder("BuiltPerson");
    own address = reflect.Class.builder("BuiltAddress");
    own person_pending = person.type();
    own address_pending = address.type();
    person.field("name", string.type());
    person.field("address", address_pending);
    address.field("owner", person_pending.optional());

    own incomplete = reflect.Interface.implementation<Named>();
    own failure_code = {
        person.build(implementations = [incomplete]);
        "missing witness did not fail"
    } catch (e) {
        reflect.errors.CompilationError => e.diagnostics[0].code,
    };

    // Failed witness validation must not freeze any member of the group.
    address.field("zip", int.type());

    own complete = incomplete.field("name");
    own person_t = person.build(implementations = [complete]);
    own address_t = address.build();
    own person_again = person.build(implementations = [complete]);
    own frozen_message = {
        address.field("late", bool.type());
        "connected builder did not freeze"
    } catch (e) {
        reflect.errors.CompilationError => e.diagnostics[0].message,
    };

    assert.equal(failure_code, "E0001");
    assert.is_true(person_t.implements(reflect.Type.of<Named>()));
    assert.equal(person_pending.resolved(), person_t.as_type());
    assert.equal(address_pending.resolved(), address_t.as_type());
    assert.equal(person_again.as_type(), person_t.as_type());
    assert.is_true(frozen_message.ends_with("`BuiltAddress` is frozen and cannot be mutated"))
}

test "map_and_builder_witnessed_classes_are_definition_equal" {
    own witness = reflect.Interface.implementation<Named>().field("name", class_field = "display_name");
    own map_t = reflect.Class.new(
        "Person",
        { "display_name": string.type() },
        implementations = [witness],
    );

    own builder = reflect.Class.builder("Person");
    builder.field("display_name", string.type());
    own builder_t = builder.build(implementations = [witness]);

    assert.is_true(map_t.as_type() != builder_t.as_type());
    assert.equal(map_t.to_baml(), builder_t.to_baml());
    assert.is_true(map_t.implements(reflect.Type.of<Named>()));
    assert.is_true(builder_t.implements(reflect.Type.of<Named>()))
}

test "resolved_pending_from_frozen_group_is_accepted_by_another_builder" {
    own child = reflect.Class.builder("ResolvedChild");
    own child_pending = child.type();
    child.field("value", string.type());
    own child_t = child.build();

    own parent = reflect.Class.builder("Parent");
    parent.field("child", child_pending);
    own parent_t = parent.build();

    assert.equal(child_pending.resolved(), child_t.as_type());
    assert.equal(parent_t.fields()[0].type, child_t.as_type())
}
