// Testing all the formatter cases for class declarations

// ===== Empty class =====
class EmptyClass {
}

// ===== Single field =====
class SingleField {
    name: string
}

// ===== Multiple fields =====
class MultiField {
    name: string
    age: int
    active: bool
}

// ===== Fields with colons =====
class ColonFields {
    name: string
    age: int
}

// ===== Field with single attribute =====
class SingleAttrField {
    @description("The user's name")
    name: string
}

// ===== Field with multiple attributes =====
class MultiAttrField {
    @description("The user's name")
    @alias("user_name")
    name: string
    @description("A summary")
    @alias("sum")
    @stream.done
    @stream.not_null
    summary: string?
}

// ===== Field type + attr exceeding limit =====
class LongAttrField {
    @description("This is an extremely long description attribute value that should push the field definition well past the default line width limit of one hundred columns")
    name: string
    @description("complex data")
    @alias("payload")
    @stream.done
    data: map<string, int | string | bool>
    @description("deeply nested config structure for testing wrapping")
    config: map<string, map<string, int | string | bool | null>>
}

// ===== Field name + long union type exceeding limit =====
class LongFieldTypes {
    very_long_field_name_that_takes_up_space: int | string | bool | float | null | int[] | string[]
    another_long_field: map<string, map<string, map<string, int | string | bool | float | null>>>
    callback_field: (first_param: int, second_param: string, third_param: bool) -> map<string, int>
    deeply_nested: (int | (string | (bool | (float | null))))[]?
}

// ===== Various type expressions on fields =====
class TypeVariety {
    simple: string
    optional: string?
    array: int[]
    nested_array:
    int[][]
    union_type: int | string
    optional_union: (int | string)?
    union_array: (int | string)[]
    generic: map<string, int>
    complex_generic: map<string, int | string | bool>
    deep_generic:
 map<string, map<string, int[]>>
    fn_type: (x: int, y: int) -> string
    paren_union_array: (int | string | bool)[]
    triple_nested: map<string, map<string, map<string, int>>>
}

// ===== Block attribute =====
@dynamic
class DynamicClass {
    name: string
}

// ===== Multiple block attributes =====
@dynamic
@streaming
class MultiBlockAttr {
    name: string
}

// ===== Trivia on class declaration (line comments) =====
// 1 class keyword leading
class // 2 class keyword trailing
// 3 name leading
TriviaClass // 4 name trailing
// 5 open brace leading
{ // 6 open brace trailing
    // 7 field leading
    name // 8 field name trailing
    // 9 colon leading
    :  // 10 colon trailing
    // 11 type leading
    string // 12 type trailing
// 13 close brace leading
} // 14 close brace trailing

///////////////////

// ===== Trivia on class declaration (block comments) =====
/* 1 class keyword leading */
class /* 2 class keyword trailing */
/* 3 name leading */
TriviaClassBlock /* 4 name trailing */
/* 5 open brace leading */
{ /* 6 open brace trailing */
    /* 7 field leading */
    name /* 8 field name trailing */
    /* 9 colon leading */
    :  /* 10 colon trailing */
    /* 11 type leading */
    string /* 12 type trailing */
/* 13 close brace leading */
} /* 14 close brace trailing */

///////////////////

// ===== Trivia on field with attributes (line comments) =====
class TriviaFieldAttrs {
    // 1 field leading
    @description // 8 attr name trailing
    // 9 open paren leading
    ( // 10 open paren trailing
    // 11 arg leading
    "the name" // 12 arg trailing
    // 13 close paren leading
    )
    name // 2 field name trailing
    // 3 colon leading
    :  // 4 colon trailing
    // 5 type leading
    string // 6 type trailing
    // 7 attr leading
     // 14 close paren trailing
}

// ===== Trivia on field with attributes (block comments) =====
class TriviaFieldAttrsBlock {
    /* 1 field leading */
    @description /* 8 attr name trailing */
    /* 9 open paren leading */
    ( /* 10 open paren trailing */
    /* 11 arg leading */
    "the name" /* 12 arg trailing */
    /* 13 close paren leading */
    )
    name /* 2 field name trailing */
    /* 3 colon leading */
    :  /* 4 colon trailing */
    /* 5 type leading */
    string /* 6 type trailing */
    /* 7 attr leading */ /* 14 close paren trailing */
}

// ===== Trivia on field with long wrapping type (line comments) =====
class TriviaLongFieldType {
    // 1 field leading
    @description // 27 attr name trailing
    ( // 28 attr open trailing
    // 29 attr arg leading
    "a long description" // 30 attr arg trailing
    )
    data // 2 field name trailing
    // 3 colon leading
    :  // 4 colon trailing
    // 5 type leading
    map // 6 map trailing
    < // 7 open angle trailing
    // 8 key type leading
    string // 9 key type trailing
    , // 10 comma trailing
    // 11 value type leading
    int // 12 first trailing
    | // 13 pipe trailing
    // 14 second leading
    string // 15 second trailing
    | // 16 pipe trailing
    // 17 third leading
    bool // 18 third trailing
    | // 19 pipe trailing
    // 20 fourth leading
    float // 21 fourth trailing
    | // 22 pipe trailing
    // 23 fifth leading
    null // 24 fifth trailing
    > // 25 close angle trailing
    // 26 attr leading
     // 31 attr close trailing
}

// ===== Trivia on field with long wrapping type (block comments) =====
class TriviaLongFieldTypeBlock {
    /* 1 field leading */
    @description /* 27 attr name trailing */
    ( /* 28 attr open trailing */
    /* 29 attr arg leading */
    "a long description" /* 30 attr arg trailing */
    )
    data /* 2 field name trailing */
    /* 3 colon leading */
    :  /* 4 colon trailing */
    /* 5 type leading */
    map /* 6 map trailing */
    < /* 7 open angle trailing */
    /* 8 key type leading */
    string /* 9 key type trailing */
    , /* 10 comma trailing */
    /* 11 value type leading */
    int /* 12 first trailing */
    | /* 13 pipe trailing */
    /* 14 second leading */
    string /* 15 second trailing */
    | /* 16 pipe trailing */
    /* 17 third leading */
    bool /* 18 third trailing */
    | /* 19 pipe trailing */
    /* 20 fourth leading */
    float /* 21 fourth trailing */
    | /* 22 pipe trailing */
    /* 23 fifth leading */
    null /* 24 fifth trailing */
    > /* 25 close angle trailing */
    /* 26 attr leading */ /* 31 attr close trailing */
}

// ===== Trivia on field with multiple attributes (line comments) =====
class TriviaMultiAttr {
    // 1 field leading
    @description // 8 first attr name trailing
    ( // 9 first attr open trailing
    // 10 arg leading
    "name" // 11 arg trailing
    )
    @alias // 14 second attr name trailing
    ( // 15 second attr open trailing
    // 16 arg leading
    "user_name" // 17 arg trailing
    )
    @stream.done
    name // 2 name trailing
    // 3 colon leading
    :  // 4 colon trailing
    // 5 type leading
    string // 6 type trailing
    // 7 first attr leading
     // 12 first attr close trailing
    // 13 second attr leading
     // 18 second attr close trailing
    // 19 third attr leading
     // 20 third attr trailing
}

// ===== Trivia on field with multiple attributes (block comments) =====
class TriviaMultiAttrBlock {
    /* 1 field leading */
    @description /* 8 first attr name trailing */
    ( /* 9 first attr open trailing */
    /* 10 arg leading */
    "name" /* 11 arg trailing */
    )
    @alias /* 14 second attr name trailing */
    ( /* 15 second attr open trailing */
    /* 16 arg leading */
    "user_name" /* 17 arg trailing */
    )
    @stream.done
    name /* 2 name trailing */
    /* 3 colon leading */
    :  /* 4 colon trailing */
    /* 5 type leading */
    string /* 6 type trailing */
    /* 7 first attr leading */ /* 12 first attr close trailing */
    /* 13 second attr leading */ /* 18 second attr close trailing */
    /* 19 third attr leading */ /* 20 third attr trailing */
}

// ===== Short class name =====
class A {
    x: int
}

// ===== Long class name exceeding limit =====
class ThisIsAnExtremelyLongClassNameThatDefinitelyExceedsTheOneHundredCharacterLineLimitAllByItself {
    x: int
}

// ===== Fields with various attribute types =====
class AttributeVariety {
    @skip
    a: string
    @alias("alt_name")
    b: string

    @description("desc")
    c: string
    @stream.done
    d: string
    @stream.not_null
    e: string
    @stream.with_state
    f: string
}

// ===== Extraneous whitespace =====
class    ExtraWhitespace    {
    @description(  "name"  )
    @alias(  "n"  )
    name:     string
    age:     int
}

// ===== Many fields =====
class ManyFields {
    field1: int
    field2: int
    field3: int
    field4: int
    field5: int
    field6: int
    field7: int
    field8: int
    field9: int
    field10: int
}

// ===== Nested class types =====
class Outer {
    inner: InnerNested
    list: InnerNested[]
    optional: InnerNested?
    mapping: map<string, InnerNested>
}

class InnerNested {
    value: int
}

// ===== Class with function member =====
class WithMethod {
    name: string

    function greet() -> string {
        "hello"
    }
}

// ===== Class with function member that has wrapping signature =====
class WithLongMethod {
    name: string

    function processData(first_input: map<string, int>, second_input: (int | string | bool)[], third_input: string) -> map<string, int | string | bool> {
        {"result": 1}
    }
}

// ===== Deeply nested class structure =====
class DeepOuter {
    level1: DeepLevel1
}

class DeepLevel1 {
    level2: DeepLevel2
    items: DeepLevel2[]
    mapping: map<string, DeepLevel2>
}

class DeepLevel2 {
    level3: DeepLevel3
    value: int | string | bool | float | null
}

class DeepLevel3 {
    data: string
    nested: map<string, map<string, int>>
}

// ===== Fields with trailing commas (Rust-style) =====
class TrailingCommas {
    name: string,
    age: int,
    active: bool,
}

// ===== Fields with trailing semicolons (TypeScript-style) =====
class TrailingSemicolons {
    name: string;
    age: int;
    active: bool;
}

// ===== Mixed delimiter styles =====
class MixedDelimiters {
    a: string,
    b: int;
    c: bool
    d: float,
}

// ===== Fields and methods mixed - fields get commas, methods don't =====
class FieldsAndMethods {
    name: string
    age: int

    function greet() -> string {
        "hello"
    }

    active: bool
}

// ===== Single field with trailing comma =====
class SingleFieldComma {
    name: string,
}

// ===== Single field with trailing semicolon =====
class SingleFieldSemicolon {
    name: string;
}

// ===== No-colon fields with delimiters =====
class NoColonDelimiters {
    name: string,
    age: int;
    active: bool
}

// ===== Fields with attributes and delimiters =====
class AttrsWithDelimiters {
    @description("name")
    name: string,
    @alias("user_age")
    age: int;
    @stream.done
    active: bool
}

// ===== Semicolon delimiter with trailing comment (trivia preservation) =====
class SemicolonTrivia {
    name: string; // trailing comment on semicolon
    age: int, // trailing comment on comma
}
