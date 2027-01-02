// `reflect.class.Builder.fields_from` copies every field of a class, in
// order, with all of its metadata.

interface Named {
    name: string,
}

/// An agent step.
@sap.Description(text = "One step")
class Action {
    /// Which tool runs.
    @sap.Alias(name = "tool_name")
    @sap.Description(text = "The tool to call.")
    tool: string,
    args: map<string, string>,
    @sap.Skip
    trace_id: string?,
}

class Person {
    name: string,
    age: int,
    implements Named {}
}

/// Every field of `copy` matches the same field of `source`: name, type and
/// each metadata attribute.
function same_fields(copy: reflect.Class, source: reflect.Class) -> bool {
    own copied = copy.fields();
    own original = source.fields();
    if (copied.length() != original.length()) {
        return false;
    }
    for (own i = 0; i < original.length(); i += 1) {
        borrow a = copied[i];
        borrow b = original[i];
        own same = a.name == b.name
            && a.type == b.type
            && a.docstring() == b.docstring();
        if (!same) {
            return false;
        }
    }
    true
}

test "fields_from_copies_every_field_and_its_metadata" {
    own action = Action.type().as_class() ?? throw "missing Action";
    own copy = reflect.Class.builder("Action").fields_from(action).build();

    assert.is_true(same_fields(copy, action));
    own fields = copy.fields();
    assert.equal(fields[0].docstring(), "Which tool runs.");
    // Only the fields: the class's own metadata stays behind.
    assert.equal(copy.tag<sap.Description>(), null);
    assert.equal(copy.docstring(), null)
}

test "fields_from_copy_renders_like_the_source_fields" {
    own source = reflect.Class.new(
        "Tagged",
        {
            "tag": string.type(),
            "count": reflect.Type.of<int?>(),
        },
    );
    own copy = reflect.Class.builder("Tagged").fields_from(source).build();

    assert.equal(copy.to_baml(), source.to_baml());
    assert.is_true(same_fields(copy, source))
}

test "fields_from_chains_with_field_and_build" {
    own action_class = reflect.Class.builder("ActionWithReason")
        .fields_from(Action.type().as_class() ?? throw "missing")
        .field("reason", string.type())
        .build();

    own names: string[] = [];
    for (borrow field in action_class.fields()) {
        names.push(field.name);
    }
    assert.equal(names.join("|"), "tool|args|trace_id|reason");
    assert.equal(action_class.fields()[3].type, string.type());
    assert.equal(action_class.fields()[0].docstring(), "Which tool runs.")
}

test "fields_from_then_a_duplicate_field_throws" {
    own action = Action.type().as_class() ?? throw "missing";
    own builder = reflect.Class.builder("Duplicate").fields_from(action);
    own code = {
        builder.field("tool", int.type());
        "duplicate did not throw"
    } catch (e) {
        reflect.errors.CompilationError => e.diagnostics[0].code,
    };
    assert.equal(code, "E0012")
}

test "fields_from_a_colliding_class_throws_and_appends_nothing" {
    own action = Action.type().as_class() ?? throw "missing";
    own builder = reflect.Class.builder("Collides").field("args", int.type());
    own message = {
        builder.fields_from(action);
        "collision did not throw"
    } catch (e) {
        reflect.errors.CompilationError => e.diagnostics[0].message,
    };
    own built = builder.build();

    assert.equal(message, "duplicate field `Collides.args`");
    assert.equal(built.fields().length(), 1);
    assert.equal(built.fields()[0].type, int.type())
}

class FlatOne {
    @baml.json.Flatten
    one: map<string, json>,
}

class FlatTwo {
    kind: "UNKNOWN",
    @baml.json.Fallback
    two: map<string, json>,
}

test "fields_from_two_classes_that_claim_the_rest_throws" {
    own one = FlatOne.type().as_class() ?? throw "missing";
    own two = FlatTwo.type().as_class() ?? throw "missing";
    own builder = reflect.Class.builder("TwoRests").fields_from(one).fields_from(two);
    own message = {
        builder.build();
        "build did not throw"
    } catch (e) {
        reflect.errors.CompilationError => e.diagnostics[0].message,
    };

    assert.equal(
        message,
        "class `TwoRests` has more than one `@baml.json.Flatten` or `@baml.json.Fallback` field"
    )
}

test "fields_from_on_a_frozen_builder_throws" {
    own action = Action.type().as_class() ?? throw "missing";
    own builder = reflect.Class.builder("Frozen");
    builder.build();
    own message = {
        builder.fields_from(action);
        "frozen builder accepted fields"
    } catch (e) {
        reflect.errors.CompilationError => e.diagnostics[0].message,
    };
    assert.is_true(message.ends_with("`Frozen` is frozen and cannot be mutated"))
}

test "fields_from_inside_a_recursive_builder_group" {
    own action = Action.type().as_class() ?? throw "missing";
    own step = reflect.Class.builder("Step");
    own plan = reflect.Class.builder("Plan");
    step.fields_from(action)
        .field("next", step.type().optional())
        .field("plan", plan.type());
    plan.field("steps", step.type().array());

    own step_t = step.build();
    own plan_t = plan.build();
    own fields = step_t.fields();

    assert.equal(fields.length(), 5);
    assert.equal(fields[0].docstring(), "Which tool runs.");
    assert.equal(fields[3].type, step_t.optional().as_type());
    assert.equal(fields[4].type, plan_t.as_type());
    assert.equal(plan_t.fields()[0].type, step_t.array().as_type())
}

test "fields_from_builds_with_an_explicit_implementation" {
    own person = Person.type().as_class() ?? throw "missing";
    own named = reflect.Type.of<Named>();

    // The interfaces are not copied: `Person` implements `Named`, the copy
    // does not until `build` is given the implementation.
    own plain = reflect.Class.builder("PlainPerson").fields_from(person).build();
    own employee = reflect.Class.builder("Employee")
        .fields_from(person)
        .field("team", string.type())
        .build(implementations = [reflect.Interface.implementation<Named>().field("name")]);

    assert.is_true(person.implements(named));
    assert.equal(plain.implements(named), false);
    assert.is_true(employee.implements(named))
}
