class ProviderSchemaExample {
  name: string
  nickname: string?
  tags: string[]
}

function provider_schema() -> json {
  baml.json.schema(ProviderSchemaExample.type())
}

function provider_schema_values() -> string {
  own schema = provider_schema()
  baml.json.path<string>(schema, ".type")
    + "|"
    + baml.json.path<string>(schema, ".properties.name.type")
    + "|"
    + baml.json.path<string[]>(schema, ".required").join(",")
    + "|"
    + baml.json.path_or<string>(
      schema,
      ".properties.missing.type",
      "missing",
    )
}

test "provider stdlib exposes typed JSON paths and schemas" {
  assert.equal(
    provider_schema_values(),
    "object|string|name,tags|missing",
  )
}

/// The kind of place the user trains in.
enum ProviderSchemaGymType {
  @sap.Description(text = "Commercial gym")
  COMMERCIAL
  @sap.Description(text = "Garage gym")
  GARAGE
  CUSTOM
}

@sap.Description(text = "A gym to save for the user.")
class ProviderSchemaGym {
  @sap.Description(text = "Short gym name.")
  name: string
  @sap.Description(text = "Where the user trains.")
  gym_type: ProviderSchemaGymType
  notes: string?
}

/// Saves a gym.
function provider_schema_save_gym(gym: ProviderSchemaGym) -> string {
  gym.name
}

// A tool's schema is reflected from its signature, so the documentation on the
// argument types is what tells the model how to fill them in.
function provider_schema_tool_descriptions() -> string[] {
  own schema = baml.json.from(ai.tools.tool(provider_schema_save_gym).input_schema)
  own gym = baml.json.path<string>(schema, ".properties.gym.description")
  own name = baml.json.path<string>(schema, ".properties.gym.properties.name.description")
  own gym_type = baml.json.path<string>(schema, ".properties.gym.properties.gym_type.description")
  own notes = baml.json.path_or<string>(schema, ".properties.gym.properties.notes.description", "none");
  [gym, name, gym_type, notes]
}

test "a reflected tool schema carries class, field and enum documentation" {
  assert.equal(
    provider_schema_tool_descriptions(),
    [
      "A gym to save for the user.",
      "Short gym name.",
      "Where the user trains.\n\nThe kind of place the user trains in.\n\n- COMMERCIAL: Commercial gym\n- GARAGE: Garage gym",
      "none",
    ],
  )
}

class ProviderSchemaAddress {
  city: string
}

class ProviderSchemaVenue {
  name: string
  address: ProviderSchemaAddress?
}

/// Books a venue.
function provider_schema_book(
  venue: ProviderSchemaVenue,
  backup: ProviderSchemaVenue?,
  billing: ProviderSchemaAddress,
) -> string {
  venue.name
}

// Each parameter is lowered by `baml.json.schema`, whose `$ref`s point at the
// schema root. The definitions they name must be at the tool schema's root,
// scoped by parameter, and not under the parameter that reached them.
function provider_schema_tool_definitions() -> string {
  own schema = baml.json.from(ai.tools.tool(provider_schema_book).input_schema)
  own reference = baml.json.path<string>(schema, ".properties.venue.properties.address.anyOf[0].$ref")
  own name = reference.replace("#/$defs/", "")
  own root_definitions = baml.json.path_or<map<string, unknown>>(schema, ".$defs", {})
  own resolved = baml.json.from(root_definitions.get(name))
  own nested = baml.json.path_or<map<string, unknown>>(schema, ".properties.venue.$defs", {}).length()
    + baml.json.path_or<map<string, unknown>>(schema, ".properties.backup.$defs", {}).length()
    + baml.json.path_or<map<string, unknown>>(schema, ".properties.billing.$defs", {}).length()
  `${reference.starts_with("#/$defs/")}|${root_definitions.length()}|${baml.json.path_or<string>(resolved, ".properties.city.type", "unresolved")}|${nested}`
}

test "a reflected tool schema keeps its definitions at the root" {
  assert.equal(provider_schema_tool_definitions(), "true|3|string|0")
}

/// Accepts two independently reflected parameter types.
function provider_schema_pair<A, B>(first: A, second: B) -> string {
  "ok"
}

test "a reflected tool keeps same-name parameter definitions distinct" {
  own left = reflect.Class.new("Collision", { "left": int.type() });
  own right = reflect.Class.new("Collision", { "right": string.type() });
  let type Left = left;
  let type Right = right;
  own schema = baml.json.from(ai.tools.tool(provider_schema_pair<Left[], Right[]>).input_schema);
  own left_ref = baml.json.path<string>(schema, ".properties.first.items.$ref");
  own right_ref = baml.json.path<string>(schema, ".properties.second.items.$ref");
  own definitions = baml.json.path<map<string, json>>(schema, ".$defs");
  assert.is_true(left_ref != right_ref);
  assert.equal(baml.json.path<string>(definitions.get(left_ref.replace("#/$defs/", "")), ".properties.left.type"), "integer");
  assert.equal(baml.json.path<string>(definitions.get(right_ref.replace("#/$defs/", "")), ".properties.right.type"), "string");
}

class ProviderSchemaNode {
  @sap.Description(text = "Keep #/$defs/Node as documentation.")
  value: string
  next: ProviderSchemaNode?
}

test "a reflected tool rebases recursive refs without changing documentation" {
  own schema = baml.json.from(ai.tools.tool(provider_schema_pair<ProviderSchemaNode, ProviderSchemaNode>).input_schema);
  own definitions = baml.json.path<map<string, json>>(schema, ".$defs");
  own left_ref = baml.json.path<string>(schema, ".properties.first.properties.next.anyOf[0].$ref");
  own right_ref = baml.json.path<string>(schema, ".properties.second.properties.next.anyOf[0].$ref");
  assert.is_true(left_ref != right_ref);
  for (borrow reference in [left_ref, right_ref]) {
    borrow definition = definitions.get(reference.replace("#/$defs/", ""));
    assert.equal(baml.json.path<string>(definition, ".properties.next.anyOf[0].$ref"), reference);
    assert.equal(baml.json.path<string>(definition, ".properties.value.description"), "Keep #/$defs/Node as documentation.");
  }
}

test "provider stdlib JSON paths preserve brackets in quoted keys" {
  own value: json = {
    "key[part]": {
      "tail]": 7,
    },
  }
  assert.equal(
    baml.json.path<int>(value, ".[\"key[part]\"][\"tail]\"]"),
    7,
  )
}

test "provider stdlib exposes schema aligned parsing" {
  assert.equal(sap.parse<int>("42"), 42)
}

/// Takes any JSON the model sends.
function provider_schema_open(extra: unknown) -> string {
  "ok"
}

// An `unknown` parameter receives the argument as the model sent it, so its
// schema is that of `json`, not the empty schema.
test "a reflected tool describes an unknown parameter as json" {
  own schema = baml.json.from(ai.tools.tool(provider_schema_open).input_schema);
  own reference = baml.json.path<string>(schema, ".properties.extra.$ref");
  assert.equal(reference, "#/$defs/extra.baml.json.json");
  own definitions = baml.json.path<map<string, json>>(schema, ".$defs");
  assert.is_true(definitions.has("extra.baml.json.json"));
}
