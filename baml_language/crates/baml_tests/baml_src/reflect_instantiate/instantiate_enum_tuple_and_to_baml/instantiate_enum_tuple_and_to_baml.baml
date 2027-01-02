// `Class.instantiate`, `Enum.value_of` and `Tuple.instantiate` accept good
// input and reject bad input with `reflect.errors.InvalidArgument`;
// `to_baml` renders classes, recursive aliases, maps and tuples; `_validate_renderable` accepts renderable types and rejects
// `unknown`, `never`, `null`, bytes, interfaces, functions and futures.

class Profile {
    name: string,
    bio: string?,
}

class Holder<T> {
    items: T[],
}

enum Status {
    @sap.Alias(name = "on")
    Active,
    Inactive,
}

interface OpenIface {
    function ping(self) -> int throws never;
}

type Node = int | Node[];
type MyFn = (x: int) -> int throws never;
type MyFut = baml.future.Future<int, never>;

function profile_rejected(own fields: map<string, unknown>) -> bool {
    { own _ = reflect.Class.instantiate<Profile>(own fields); false } catch (e) { reflect.errors.InvalidArgument => true }
}

function status_rejected(name: string) -> bool {
    { own _ = reflect.Enum.value_of<Status>(name); false } catch (e) { reflect.errors.InvalidArgument => true }
}

function renders(t: reflect.Type) -> bool {
    { t._validate_renderable(); true } catch (e) { reflect.errors.CompilationError => false }
}

test "instantiate fills an omitted nullable field with null" {
    own p = reflect.Class.instantiate<Profile>({ "name": "Ada" });
    assert.equal(p.name, "Ada")
    assert.equal(p.bio, null)
}

test "instantiate rejects a missing required field and an extra field" {
    assert.is_true(profile_rejected({}))
    assert.is_true(profile_rejected({ "name": "A", "z": 1 }))
}

test "instantiate rejects a non-class and a kind view class" {
    own non_class = { own _ = reflect.Class.instantiate<int>({}); false } catch (e) { reflect.errors.InvalidArgument => true };
    assert.is_true(non_class)
    own kind_view = { own _ = reflect.Class.instantiate<reflect.Class>({ "_ty": int.type() }); false } catch (e) { reflect.errors.InvalidArgument => true };
    assert.is_true(kind_view)
}

// Containers are invariant: an `unknown[]` is not an `int[]`, whatever it holds.
test "instantiate rejects an unknown list for a typed list field" {
    own invariant = {
        own xs: unknown[] = [1];
        own _ = reflect.Class.instantiate<Holder<int>>({ "items": xs });
        false
    } catch (e) {
        reflect.errors.InvalidArgument => true,
    };
    assert.is_true(invariant)
}

test "value_of takes declared names, not aliases, and only for enums" {
    assert.equal(reflect.Enum.value_of<Status>("Active"), Status.Active)
    assert.is_true(status_rejected("Nope"))
    assert.is_true(status_rejected("on"))
    own non_enum = { own _ = reflect.Enum.value_of<int>("Active"); false } catch (e) { reflect.errors.InvalidArgument => true };
    assert.is_true(non_enum)
}

test "Tuple.instantiate builds a tuple" {
    own tup = reflect.Tuple.instantiate<(int, string)>([42, "hi"]);
    assert.equal(reflect.Tuple.get_element(tup, 0), 42)
    assert.equal(reflect.Tuple.get_element(tup, 1), "hi")
}

test "to_baml renders fields, aliases, maps and tuples" {
    assert.contains(reflect.Type.of<Profile>().to_baml(), "bio: string?")
    assert.contains(reflect.Type.of<Node>().to_baml(), "Node")
    assert.contains(reflect.Type.of<map<string, int>>().to_baml(), "map<string, int>")
    assert.contains(reflect.Type.of<(int, string)>().to_baml(), "(int, string)")
}

test "validate_renderable accepts classes, generic classes and enums" {
    assert.is_true(renders(reflect.Type.of<Profile>()))
    assert.is_true(renders(reflect.Type.of<Holder<int>>()))
    assert.is_true(renders(reflect.Type.of<Status>()))
}

test "validate_renderable rejects types with no rendering" {
    assert.is_true(!renders(reflect.Type.of<unknown>()))
    assert.is_true(!renders(reflect.Type.of<never>()))
    assert.is_true(!renders(reflect.Type.of<null>()))
    assert.is_true(!renders(reflect.Type.of<uint8array>()))
    assert.is_true(!renders(reflect.Type.of<OpenIface>()))
    assert.is_true(!renders(reflect.Type.of<MyFn>()))
    assert.is_true(!renders(reflect.Type.of<MyFut>()))
}
