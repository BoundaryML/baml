import "./baml_sdk/index.js";
import { describe, expect, it } from "vitest";
import { GenericBox  } from "./baml_sdk/generic_tests/index.js";

// A static method of a generic class that uses the class's type parameter:
// with no receiver, the arguments bind it, or `$types` names it.
describe("function_calls — generic statics", async () => {
  // SDK_PARITY_LINT(skip): the class-TypeVar static is covered by Go's Test_generic methods test and by Python and TypeScript here (review/gap-ledger)
  it("generic_calls_genericbox_static_class_type_param", async () => {
    expect(await GenericBox.static_echo(11)).toBe(11);
    expect(await GenericBox.static_echo("x")).toBe("x");
    expect(await (GenericBox.static_echo as any)(11, { $types: { T: "int" } })).toBe(11);
    expect(await GenericBox.static_pair(11, "text")).toBe("int | string");
  });
});
