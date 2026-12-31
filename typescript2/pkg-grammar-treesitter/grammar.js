/**
 * Tree-sitter grammar for BAML (Boundary Markup Language).
 *
 * Source of truth for the language shape:
 *   - baml_language/crates/baml_syntax/src/token.rs   (token forms)
 *   - baml_language/crates/baml_syntax/src/nodes/     (node taxonomy)
 *   - baml_language/crates/baml_syntax/src/ops.rs     (precedence table)
 *   - typescript2/pkg-grammar/tests/fixtures/*.baml            (the quality bar)
 *
 * Design notes:
 *   - No external scanner.
 *   - Statements inside blocks may omit `;` (the real parser is newline
 *     tolerant), so `;` is modeled as an optional terminator / empty statement.
 *   - Identifiers may contain hyphens (`gpt-4o`) and `$`-joined segments
 *     (`Foo$bar`), mirroring the real lexer's Word regex. `a-b` is therefore a
 *     single identifier, exactly like the real lexer (subtraction requires
 *     whitespace or a non-word operand, which is what the fixtures do).
 *
 * Binary precedence mirrors parser.rs::infix_binding_power (higher = tighter).
 */

const PREC = {
  ASSIGN: -1, // = += -= ... (right assoc; parser bp (2,1))
  CATCH: 1,
  COALESCE: 2, // ?? (parser forbids mixing with ||; we just rank it low)
  OR: 3,
  AND: 4,
  BIT_OR: 5,
  BIT_XOR: 6,
  BIT_AND: 7,
  EQUALITY: 8,
  COMPARE: 9,
  SHIFT: 10,
  ADD: 11,
  MUL: 12,
  UNARY: 13,
  CALL: 14,
  MEMBER: 15,
};

// `drop (x)` calls a function named `drop`, and `mut - 1` reads a variable, so
// where both readings of a word are possible the name wins.
const HELD = -2;

// Matches the lexer's Word token: hyphens allowed inside, `$`-joined segments,
// or a `$`-prefixed word ($watch). A trailing `$` is rejected (see tokens.rs).
const IDENT_REGEX =
  /(\$[a-zA-Z_][a-zA-Z0-9_]*)|([a-zA-Z_][a-zA-Z0-9_-]*(\$[a-zA-Z_][a-zA-Z0-9_-]*)*)/;

function commaSep1(rule) {
  return seq(rule, repeat(seq(',', rule)), optional(','));
}

function tuple($, rule) {
  return seq('(', rule, ',', optional(commaSep1(rule)), ')');
}

function commaSep(rule) {
  return optional(commaSep1(rule));
}

// `type` and the ownership words are keywords only where they say something
// about what follows. Where a name could stand too, the lexer still yields the
// keyword, so a rule there takes both.
function name($, as = $.identifier) {
  return choice(
    as === $.identifier ? $.identifier : alias($.identifier, as),
    alias($.ownership_identifier, as),
    alias($.type_identifier, as),
  );
}

// A statement with its `;`. Each one without it costs something, so `drop x`
// reads as one statement and not as the two names `drop` and `x`.
function ended(rule, precedence = 0) {
  return prec.right(
    choice(
      prec.dynamic(precedence, seq(rule, ';')),
      prec.dynamic(precedence - 2, rule),
    ),
  );
}

function heldValue($) {
  return choice($._expression, $.held_expression);
}

function dottedName($) {
  return seq($.identifier, repeat(seq('.', $.identifier)));
}

// The word in front of a binding.
const BINDING_WORD = choice('own', 'borrow');

const BACKTICK_CHUNK = token(prec(2, /[^`\\$]+/));

function backtickString($, ticks, open = (tick) => tick) {
  const tick = '`'.repeat(ticks);
  const innerTicks = [];
  for (let i = 1; i < ticks; i++) innerTicks.push('`'.repeat(i));
  return seq(
    open(tick),
    repeat(
      choice(
        alias(BACKTICK_CHUNK, $.string_content),
        ...innerTicks.map((t) => alias(t, $.string_content)),
        $.escape_sequence,
        $.interpolation,
        alias('$', $.string_content),
      ),
    ),
    tick,
  );
}

module.exports = grammar({
  name: 'baml',

  word: ($) => $.identifier,

  extras: ($) => [/\s/, $.comment, $.block_comment],

  supertypes: ($) => [$._expression, $._type, $._pattern, $._statement],

  conflicts: ($) => [
    // `Foo {` — constructor body vs. the `{` of a following block (then-block
    // of `if`, match block, test body, ...). GLR forks; the constructor wins
    // via dynamic precedence only when both parses complete.
    [$.constructor_expression, $._expression],
    // `x.upcast <` — the type arguments of an upcast vs. a comparison of a
    // member named `upcast`. GLR forks; the member reading has the lower
    // dynamic precedence, so it wins only when the upcast does not complete.
    [$.upcast_expression, $.upcast_identifier],
    // `(x` — lambda parameter list vs. parenthesized expression.
    [$.parameter, $._expression],
    [$.function_type_parameters, $.lambda_parameters],
    [$.function_type_parameter, $.parameter],
    [$.parameter, $.type_path, $._expression],
    // `(int` in type position — function-type params vs parenthesized type.
    [$.function_type_parameter, $.parenthesized_type],
    [$.function_type_parameter, $.parenthesized_type, $.type_pattern],
    // `(int,` — function-type params vs tuple type; `->` decides.
    [$.function_type_parameter, $.tuple_type],
    [$.function_type_parameter, $.tuple_type, $.type_pattern],
    // `f <` — explicit type arguments (a call, or a specialized function
    // value) vs. less-than comparison.
    [
      $.call_expression,
      $.specialized_expression,
      $.binary_expression,
      $.unary_expression,
    ],
    [$.call_expression, $.specialized_expression, $.binary_expression],
    [
      $.call_expression,
      $.specialized_expression,
      $.binary_expression,
      $.await_expression,
    ],
    [
      $.call_expression,
      $.specialized_expression,
      $.binary_expression,
      $.binding_lifetime_expression,
    ],
    // `f<int>(` — a call with type arguments vs. a call of a specialized
    // value; the call wins by dynamic precedence.
    [$.call_expression, $.specialized_expression],
    // `f(name = value)` named argument vs assignment expression.
    [$._expression, $.named_argument],
    [$._expression, $.named_type_argument],
    [$.type_path, $._expression],
    [$.type_path, $._expression, $.constructor_expression],
    [$.literal_type, $._expression],
    // `v is int | bool` — the union belongs to the pattern, not to a bitwise
    // `|` on the is-expression result (dynamic prec on union_pattern).
    [$._is_pattern, $.is_union_pattern],
    // The ownership words alone are names.
    [$.binding_declaration, $.ownership_identifier],
    [$._condition_binding, $.ownership_identifier],
    [$.hold_pattern, $.ownership_identifier],
    [$.hold_is_pattern, $.ownership_identifier],
    [$.binding_pattern, $.ownership_identifier],
    [$.function_type_parameter, $.ownership_identifier],
    [$.held_expression, $.ownership_identifier],
    [$.held_place, $.ownership_identifier],
    [$.lends_clause, $.ownership_identifier],
    [$.drop_statement, $.ownership_identifier],
    [$.lend_expression, $.ownership_identifier],
    [$.binding_lifetime_expression, $.ownership_identifier],
    // `own T` in parentheses: a variable, a parameter or a parameter's type.
    [$.type_path, $.binding_pattern],
    [$.type_path, $.bound_type_path],
    [$._type, $.bound_type_pattern],
    [$.parameter, $.type_path],
    [$.parameter, $.type_pattern],
    [$.function_type_parameter, $.type_pattern],
    // `mut (int) -> void` as a parameter: the word belongs to the function type
    // or to the parameter.
    [$.function_type],
    // `(name?: T)` vs `(T?)`.
    [$.function_type_parameter, $.type_path],
    // `x is A.B`, where the member can belong to the type or to the result.
    [$.type_path],
    [$.type_path, $.destructure_pattern],
    // `T |mut a| {`: a capture list after a type or a name vs `|` in them.
    [$.throws_clause, $.union_type],
    [$.held_place, $.type_path],
    [$.held_place, $._expression],
    // `type` alone is a name.
    [$.type_binding, $.type_identifier],
    [$._for_in_header, $.template_for_open],
    // `spawn { .. }`: a block is an expression, so it could read as the
    // task's name with the body still to come. The body is required, so
    // the name-first parse only completes when a second block follows;
    // the negative dynamic precedence on the name settles that tie the
    // way the real parser's condition position does.
    [$._expression, $.spawn_expression],
    // `quote` alone is a name.
    [$.quote_identifier, $.quote_expression],
    // `scope` alone is a name.
    [$.scope_identifier, $.scope_expression],
  ],

  rules: {
    source_file: ($) => repeat($._declaration),

    _declaration: ($) =>
      choice(
        $.class_declaration,
        $.enum_declaration,
        $.interface_declaration,
        $.implements_for_declaration,
        $.function_declaration,
        $.macro_declaration,
        $.macro_attribute,
        $.type_alias_declaration,
        $.test_declaration,
        $.testset_declaration,
        $.global_declaration,
        $.empty_statement,
      ),

    class_declaration: ($) =>
      seq(
        repeat($.attribute),
        'class',
        field('name', $.identifier),
        optional(field('type_parameters', $.generic_parameters)),
        field('body', $.class_body),
      ),

    class_body: ($) => seq('{', repeat($._class_member), '}'),

    _class_member: ($) =>
      choice(
        $.field_declaration,
        $.function_declaration,
        $.macro_attribute,
        $.implements_block,
        $.empty_statement,
      ),

    field_declaration: ($) =>
      prec.right(
        seq(
          repeat($.attribute),
          optional('mut'),
          // Contextual keywords are names here, since the colon follows.
          field(
            'name',
            choice(
              name($),
              alias(choice('throws', 'implements'), $.identifier),
            ),
          ),
          ':',
          field('type', $._type),
          optional(choice(',', ';')),
        ),
      ),

    enum_declaration: ($) =>
      seq(
        repeat($.attribute),
        'enum',
        field('name', $.identifier),
        field('body', $.enum_body),
      ),

    enum_body: ($) =>
      seq('{', repeat(choice($.enum_variant, $.empty_statement)), '}'),

    enum_variant: ($) =>
      prec.right(
        seq(
          repeat($.attribute),
          field('name', $.identifier),
          optional(choice(',', ';')),
        ),
      ),

    interface_declaration: ($) =>
      seq(
        repeat($.attribute),
        'interface',
        field('name', $.identifier),
        optional(field('type_parameters', $.generic_parameters)),
        optional($.requires_clause),
        field('body', $.interface_body),
      ),

    requires_clause: ($) => seq('requires', commaSep1($._type)),

    interface_body: ($) =>
      seq(
        '{',
        repeat(
          choice(
            $.field_declaration,
            $.function_declaration,
            $.macro_attribute,
            $.associated_type_declaration,
            $.empty_statement,
          ),
        ),
        '}',
      ),

    associated_type_declaration: ($) =>
      prec.right(
        seq(
          'type',
          field('name', $.identifier),
          optional(seq('extends', field('bound', $._type))),
          optional(seq('=', field('value', $._type))),
          optional(choice(',', ';')),
        ),
      ),

    // `implements Iface<Args> { ... }` inside a class body. The lexer has
    // both `implements` and `implement` (tokens.rs), and the parser accepts
    // them interchangeably here and in `implements … for` (parser.rs
    // parse_implements_block / parse_implements_for).
    implements_block: ($) =>
      seq(
        choice('implements', 'implement'),
        field('interface', $._type),
        field('body', $.implements_body),
      ),

    implements_for_declaration: ($) =>
      seq(
        choice('implements', 'implement'),
        optional(field('type_parameters', $.generic_parameters)),
        field('interface', $._type),
        'for',
        field('target', $._type),
        field('body', $.implements_body),
      ),

    implements_body: ($) =>
      seq(
        '{',
        repeat(
          choice(
            $.function_declaration,
            $.macro_attribute,
            $.associated_type_declaration,
            $.field_link,
            $.empty_statement,
          ),
        ),
        '}',
      ),

    field_link: ($) =>
      prec.right(
        seq(
          field('interface_field', $.identifier),
          'as',
          field('class_field', $.identifier),
          optional(choice(',', ';')),
        ),
      ),

    function_declaration: ($) =>
      prec.right(
        seq(
          'function',
          field('name', $.identifier),
          optional(field('type_parameters', $.generic_parameters)),
          field('parameters', $.parameter_list),
          optional(
            seq('->', field('return_type', $._type), optional($.lends_clause)),
          ),
          optional($.throws_clause),
          optional(field('body', $.function_body)),
        ),
      ),

    // `macro function logged(f: ast.Function) -> ast.Item[] { ... }`
    macro_declaration: ($) => seq('macro', $.function_declaration),

    // `#[tools.logged(level = 2)]`, before the declaration that it changes.
    macro_attribute: ($) =>
      seq(
        '#[',
        field('name', $.attribute_name),
        optional(field('arguments', $.attribute_arguments)),
        ']',
      ),

    parameter_list: ($) => seq('(', commaSep($.parameter), ')'),

    parameter: ($) =>
      seq(
        optional(choice('mut', 'own', 'last')),
        field('name', name($)),
        optional(seq(':', field('type', $._type))),
        optional(seq('=', field('default', $._expression))),
      ),

    // `lends { a.items, mut b }`, what the result borrows from.
    lends_clause: ($) =>
      seq('lends', optional('mut'), '{', commaSep($.held_place), '}'),

    // `|mut total, own cart.items|` in front of the body of a closure.
    capture_list: ($) => seq('|', commaSep1($.held_place), '|'),

    held_place: ($) =>
      seq(
        optional(choice('mut', 'own')),
        name($),
        repeat(seq('.', choice($.identifier, $.tuple_index))),
      ),

    throws_clause: ($) => prec(1, seq('throws', field('error', $._type))),

    function_body: ($) => seq('{', repeat($._statement), '}'),

    test_declaration: ($) =>
      seq(
        'test',
        optional(field('name', $._test_name)),
        field('body', $.test_body),
      ),

    // Test/testset names: `"literal"`, `ident`, or a dynamic concatenation
    // like `"prefix" + baml.unstable.string(i)` (full expressions would be
    // ambiguous with the body block).
    _test_name: ($) =>
      choice(
        $.string,
        $.identifier,
        alias($.test_name_concat, $.binary_expression),
      ),

    test_name_concat: ($) =>
      seq(
        field('left', choice($.string, $.identifier)),
        field('operator', '+'),
        field('right', $._expression),
      ),

    test_body: ($) => seq('{', repeat($._statement), '}'),

    testset_declaration: ($) =>
      seq(
        'testset',
        optional(field('name', $._test_name)),
        field('body', $.test_body),
      ),

    type_alias_declaration: ($) =>
      prec.right(
        seq(
          'type',
          field('name', $.identifier),
          optional(field('type_parameters', $.generic_parameters)),
          '=',
          field('value', $._type),
          optional(';'),
        ),
      ),

    generic_parameters: ($) => seq('<', commaSep1($.generic_parameter), '>'),

    generic_parameter: ($) =>
      seq(
        field('name', $.identifier),
        optional(
          seq(
            'extends',
            field('bound', seq($._type, repeat(seq('&', $._type)))),
          ),
        ),
      ),

    attribute: ($) =>
      seq(
        '@',
        field('name', $.attribute_name),
        optional(field('arguments', $.attribute_arguments)),
      ),

    attribute_name: ($) => seq($.identifier, repeat(seq('.', $.identifier))),

    attribute_arguments: ($) => seq('(', commaSep($._expression), ')'),

    _type: ($) =>
      choice(
        $.union_type,
        $.optional_type,
        $.array_type,
        $.type_path,
        $.function_type,
        $.parenthesized_type,
        $.tuple_type,
        $.literal_type,
      ),

    union_type: ($) =>
      prec.left(1, seq(field('left', $._type), '|', field('right', $._type))),

    // Postfix suffixes bind tighter than `|`: `int | string[]` is
    // `int | (string[])`. Optional `T?` and array `T[]` may stack.
    optional_type: ($) => prec(3, seq(field('type', $._type), '?')),

    // `own[] => ...` checks a list of the class `own`, and binds nothing.
    array_type: ($) =>
      prec.dynamic(3, prec(3, seq(field('type', $._type), '[', ']'))),

    type_path: ($) =>
      seq(
        name($),
        repeat(seq('.', $.identifier)),
        optional(field('type_arguments', $.type_arguments)),
      ),

    type_arguments: ($) =>
      seq('<', commaSep1(choice($._type, $.named_type_argument)), '>'),

    named_type_argument: ($) =>
      seq(field('name', name($)), '=', field('type', $._type)),

    // `(x: int, y: int) -> string throws E`, `once () -> int` — the return type extends as far
    // right as possible (`(int) -> T | (string) -> T` nests into the return).
    function_type: ($) =>
      prec.right(
        2,
        seq(
          optional(choice('mut', 'once')),
          field('parameters', $.function_type_parameters),
          '->',
          field('return_type', $._type),
          optional($.lends_clause),
          optional($.throws_clause),
        ),
      ),

    function_type_parameters: ($) =>
      seq('(', commaSep($.function_type_parameter), ')'),

    function_type_parameter: ($) =>
      seq(
        // In `mut (int) -> void` the word belongs to the function type.
        optional(choice(prec.dynamic(-1, 'mut'), 'own')),
        optional(seq(field('name', name($)), optional('?'), ':')),
        field('type', $._type),
      ),

    parenthesized_type: ($) => seq('(', $._type, ')'),

    tuple_type: ($) => tuple($, $._type),

    literal_type: ($) => choice($.string, $.number, $.boolean, $.null),

    _statement: ($) =>
      choice(
        $.type_binding,
        $.binding_declaration,
        $.drop_statement,
        $.expression_statement,
        $.while_statement,
        $.for_statement,
        $.defer_statement,
        $.test_declaration,
        $.testset_declaration,
        $.function_declaration,
        $.empty_statement,
      ),

    empty_statement: (_) => ';',

    expression_statement: ($) => ended($._expression),

    // The value is required: `own (a)` without one is a call.
    binding_declaration: ($) =>
      prec.right(
        prec.dynamic(
          1,
          seq(
            BINDING_WORD,
            field('pattern', $._bound_pattern),
            '=',
            field('value', $._expression),
            optional(field('else', $.else_clause)),
            optional(';'),
          ),
        ),
      ),

    // A global has one name, never a destructure.
    global_declaration: ($) =>
      prec.right(
        seq(
          'global',
          field('name', $.identifier),
          optional(seq(':', field('type', $._type))),
          '=',
          field('value', $._expression),
          optional(';'),
        ),
      ),

    // `type T extends I & J = value else { ... };` in a body.
    type_binding: ($) =>
      prec.right(
        prec.dynamic(
          1,
          seq(
            'type',
            field('name', $.identifier),
            optional(
              seq(
                'extends',
                field('bound', seq($._type, repeat(seq('&', $._type)))),
              ),
            ),
            '=',
            field('value', $._expression),
            optional(field('else', $.else_clause)),
            optional(';'),
          ),
        ),
      ),

    else_clause: ($) => seq('else', field('body', $.block)),

    drop_statement: ($) =>
      ended(seq('drop', field('value', $._expression)), HELD),

    // `own x = f()` as the condition of an `if` or a `while`.
    _condition_binding: ($) =>
      prec.dynamic(
        1,
        seq(
          BINDING_WORD,
          field('pattern', $._bound_pattern),
          '=',
          field('value', $._expression),
        ),
      ),

    while_statement: ($) =>
      prec.right(
        seq(
          'while',
          choice(
            field('condition', $._expression),
            $._condition_binding,
            seq('(', $._condition_binding, ')'),
          ),
          field('body', $.block),
          optional(';'),
        ),
      ),

    for_statement: ($) =>
      prec.right(
        seq(
          'for',
          choice(seq('(', $._for_header, ')'), $._for_in_header),
          field('body', $.block),
          optional(';'),
        ),
      ),

    _for_header: ($) => choice($._for_in_header, $._for_c_header),

    _for_in_header: ($) =>
      seq(
        BINDING_WORD,
        field('pattern', $._bound_pattern),
        'in',
        field('iterable', $._expression),
      ),

    _for_c_header: ($) =>
      seq(
        field('initializer', $.binding_declaration),
        // binding_declaration consumes its own `;`; two more sections follow.
        field('condition', $._expression),
        ';',
        field('update', $._expression),
      ),

    defer_statement: ($) =>
      prec.right(seq('defer', field('body', $.block), optional(';'))),

    _expression: ($) =>
      choice(
        name($),
        $.number,
        $.boolean,
        $.null,
        $.string,
        $.byte_string,
        $.raw_quoted_string,
        $.backtick_string,
        $.tagged_template,
        $.member_expression,
        $.tuple_field_expression,
        $.upcast_expression,
        $.index_expression,
        $.call_expression,
        $.optional_call_expression,
        $.specialized_expression,
        $.constructor_expression,
        $.parenthesized_expression,
        $.tuple_expression,
        $.array_expression,
        $.map_expression,
        $.lambda_expression,
        $.block,
        $.if_expression,
        $.match_expression,
        $.catch_expression,
        $.is_expression,
        $.binary_expression,
        $.coalesce_expression,
        $.unary_expression,
        $.assignment_expression,
        $.await_expression,
        $.lend_expression,
        $.binding_lifetime_expression,
        $.spawn_expression,
        $.quote_expression,
        $.scope_expression,
        $.throw_expression,
        $.return_expression,
        $.break_expression,
        $.continue_expression,
        alias($.quote_identifier, $.identifier),
        alias($.scope_identifier, $.identifier),
      ),

    // `quote` is only a keyword before a block.
    quote_identifier: (_) => prec.dynamic(-1, 'quote'),

    // `scope` is only a keyword before a block.
    scope_identifier: (_) => prec.dynamic(-1, 'scope'),

    // Names, unless what the word is about comes right after them.
    ownership_identifier: (_) =>
      prec.dynamic(
        -1,
        choice(
          'own',
          'borrow',
          'mut',
          'last',
          'once',
          'lends',
          'drop',
          'lend',
          prec(PREC.UNARY, 'binding_lifetime'),
        ),
      ),

    // `type` is only a keyword before a name.
    type_identifier: (_) => prec.dynamic(-1, 'type'),

    member_expression: ($) =>
      prec(
        PREC.MEMBER,
        seq(
          field('object', $._expression),
          field('operator', choice('.', '?.')),
          field(
            'property',
            alias(
              choice($.identifier, $.upcast_identifier),
              $.property_identifier,
            ),
          ),
        ),
      ),

    // `upcast` is contextual: `x.upcast` and `x.upcast()` name a member, and
    // only `.upcast<T>()` is an upcast.
    upcast_identifier: (_) => prec.dynamic(-1, prec(PREC.MEMBER, 'upcast')),

    tuple_field_expression: ($) =>
      prec(
        PREC.MEMBER,
        seq(
          field('object', $._expression),
          field('operator', choice('.', '?.')),
          field('field', $.tuple_index),
        ),
      ),

    // `expr.upcast<Iface>()` — explicit interface upcast (BEP-044). Written
    // like a call; the parentheses are part of the expression and hold nothing.
    upcast_expression: ($) =>
      prec(
        PREC.MEMBER,
        seq(
          field('object', $._expression),
          '.',
          'upcast',
          '<',
          field('type', $._type),
          '>',
          '(',
          ')',
        ),
      ),

    index_expression: ($) =>
      prec(
        PREC.CALL,
        seq(
          field('object', $._expression),
          optional(field('operator', '?.')),
          '[',
          field('index', $._expression),
          ']',
        ),
      ),

    call_expression: ($) =>
      prec(
        PREC.CALL,
        seq(
          field('function', $._expression),
          optional(field('type_arguments', $.type_arguments)),
          field('arguments', $.arguments),
        ),
      ),

    // `same<int>`: a generic function specialized as a value, with no call
    // (`own g = same<int>;`). A `(` after the type arguments makes it a call
    // instead, and a comparison (`a < b`) reads as one, as the real parser
    // decides both.
    specialized_expression: ($) =>
      prec.dynamic(
        -1,
        prec(
          PREC.CALL,
          seq(
            field('function', $._expression),
            field('type_arguments', $.type_arguments),
          ),
        ),
      ),

    optional_call_expression: ($) =>
      prec(
        PREC.CALL,
        seq(
          field('function', $._expression),
          '?.',
          field('arguments', $.arguments),
        ),
      ),

    arguments: ($) =>
      seq('(', commaSep(choice(heldValue($), $.named_argument)), ')'),

    // `mut x`, `own x` as an argument, or as a value in an object, a list or a
    // map.
    held_expression: ($) =>
      prec.right(
        prec.dynamic(
          HELD,
          seq(choice('mut', 'own'), field('value', $._expression)),
        ),
      ),

    named_argument: ($) =>
      prec.dynamic(
        1,
        seq(field('name', name($)), '=', field('value', heldValue($))),
      ),

    // `User { name: "x", ...rest }` — fields require `:` (or spread), which
    // is what lets GLR discard bogus constructor parses of `if x {` blocks.
    constructor_expression: ($) =>
      prec.dynamic(
        1,
        seq(
          field(
            'type',
            choice(
              name($),
              alias($.quote_identifier, $.identifier),
              alias($.scope_identifier, $.identifier),
              $.member_expression,
            ),
          ),
          optional(field('type_arguments', $.type_arguments)),
          field('body', $.constructor_body),
        ),
      ),

    constructor_body: ($) =>
      seq('{', commaSep(choice($.constructor_field, $.spread_element)), '}'),

    constructor_field: ($) =>
      seq(
        field('name', name($, $.property_identifier)),
        ':',
        field('value', heldValue($)),
      ),

    spread_element: ($) => seq('...', $._expression),

    parenthesized_expression: ($) => seq('(', $._expression, ')'),

    tuple_expression: ($) => tuple($, $._expression),

    array_expression: ($) =>
      seq('[', commaSep(choice(heldValue($), $.spread_element)), ']'),

    map_expression: ($) =>
      seq('{', commaSep1(choice($.map_entry, $.spread_element)), '}'),

    map_entry: ($) =>
      seq(field('key', $.string), ':', field('value', heldValue($))),

    lambda_expression: ($) =>
      seq(
        field('parameters', $.lambda_parameters),
        '->',
        optional(field('return_type', $._type)),
        optional($.lends_clause),
        optional($.throws_clause),
        optional(field('captures', $.capture_list)),
        field('body', $.block),
      ),

    lambda_parameters: ($) => seq('(', commaSep($.parameter), ')'),

    block: ($) => seq('{', repeat($._statement), '}'),

    if_expression: ($) =>
      prec.right(
        seq(
          'if',
          choice(
            field('condition', $._expression),
            $._condition_binding,
            seq('(', $._condition_binding, ')'),
          ),
          field('consequence', $.block),
          optional(
            seq('else', field('alternative', choice($.block, $.if_expression))),
          ),
        ),
      ),

    match_expression: ($) =>
      seq(
        'match',
        field('value', choice($._expression, $.match_ascription)),
        field('body', $.match_body),
      ),

    match_ascription: ($) =>
      seq('(', $._expression, ':', field('type', $._type), ')'),

    match_body: ($) => seq('{', repeat($.match_arm), '}'),

    match_arm: ($) =>
      prec.right(
        seq(
          field('pattern', $._pattern),
          optional(field('guard', $.match_guard)),
          '=>',
          field('value', $._expression),
          optional(choice(',', ';')),
        ),
      ),

    match_guard: ($) => seq('if', $._expression),

    catch_expression: ($) =>
      prec.left(PREC.CATCH, seq($._expression, $.catch_clause)),

    catch_clause: ($) =>
      seq(
        choice('catch', 'catch_all'),
        optional(
          seq(
            '(',
            field('binding', $.identifier),
            optional(seq(',', field('stack_trace', $.identifier))),
            ')',
          ),
        ),
        '{',
        repeat($.match_arm),
        '}',
      ),

    // `v is int | bool` — Rust matches!-style pattern test. Like the real
    // parser's condition-position rule, the RHS suppresses top-level
    // destructure patterns so `if r is Empty { ... }` keeps the `{` for the
    // then-block (write `(r is Empty { f })` to destructure).
    is_expression: ($) =>
      prec.left(
        PREC.COMPARE,
        seq(
          field('value', $._expression),
          'is',
          field('pattern', $._is_pattern),
        ),
      ),

    _is_pattern: ($) =>
      choice($._is_pattern_atom, alias($.is_union_pattern, $.union_pattern)),

    is_union_pattern: ($) =>
      prec.right(
        prec.dynamic(
          1,
          seq($._is_pattern_atom, repeat1(seq('|', $._is_pattern_atom))),
        ),
      ),

    _is_pattern_atom: ($) =>
      choice(
        alias($.hold_is_pattern, $.hold_pattern),
        $.wildcard_pattern,
        $.array_pattern,
        $.paren_pattern,
        $.tuple_pattern,
        $.type_pattern,
      ),

    binary_expression: ($) => {
      const table = [
        ['||', PREC.OR],
        ['&&', PREC.AND],
        ['|', PREC.BIT_OR],
        ['^', PREC.BIT_XOR],
        ['&', PREC.BIT_AND],
        ['==', PREC.EQUALITY],
        ['!=', PREC.EQUALITY],
        ['<', PREC.COMPARE],
        ['>', PREC.COMPARE],
        ['<=', PREC.COMPARE],
        ['>=', PREC.COMPARE],
        ['<<', PREC.SHIFT],
        ['>>', PREC.SHIFT],
        ['+', PREC.ADD],
        ['-', PREC.ADD],
        ['*', PREC.MUL],
        ['/', PREC.MUL],
        ['%', PREC.MUL],
      ];
      return choice(
        ...table.map(([op, p]) =>
          prec.left(
            p,
            seq(
              field('left', $._expression),
              field('operator', op),
              field('right', $._expression),
            ),
          ),
        ),
      );
    },

    coalesce_expression: ($) =>
      prec.left(
        PREC.COALESCE,
        seq(field('left', $._expression), '??', field('right', $._expression)),
      ),

    unary_expression: ($) =>
      prec(
        PREC.UNARY,
        seq(
          field('operator', choice('!', '-', '~', '+')),
          field('operand', $._expression),
        ),
      ),

    assignment_expression: ($) =>
      prec.right(
        PREC.ASSIGN,
        seq(
          field('left', $._expression),
          field(
            'operator',
            choice(
              '=',
              '+=',
              '-=',
              '*=',
              '/=',
              '%=',
              '&=',
              '|=',
              '^=',
              '<<=',
              '>>=',
            ),
          ),
          field('right', $._expression),
        ),
      ),

    await_expression: ($) =>
      prec(PREC.UNARY, seq('await', field('value', $._expression))),

    // Ends the function with a borrow: `lend cart.items`.
    lend_expression: ($) =>
      prec.right(
        prec.dynamic(HELD, seq('lend', field('value', $._expression))),
      ),

    binding_lifetime_expression: ($) =>
      prec(
        PREC.UNARY,
        prec.dynamic(
          HELD,
          seq('binding_lifetime', field('value', $._expression)),
        ),
      ),

    // `spawn { ... }` | `spawn NAME { ... }` |
    // `spawn NAME? with MODIFIER, MODIFIER { ... }`
    //
    // The name labels the task and the modifiers transform its plan; both are
    // ordinary expressions, so the `{` that opens the body is what ends the
    // list. As in a condition position, a name that could also read as a
    // constructor (`spawn Foo { .. }`) parses as the name plus the body: the
    // other split leaves the body missing, so GLR discards it.
    spawn_expression: ($) =>
      seq(
        'spawn',
        optional(field('name', prec.dynamic(-1, $._expression))),
        optional(seq('with', commaSep1(field('modifier', $._expression)))),
        optional(field('captures', $.capture_list)),
        field('body', $.block),
      ),

    // `quote { ... }`: the code that a macro makes. `$name` in it is a splice.
    quote_expression: ($) =>
      prec.dynamic(1, seq('quote', field('body', $.block))),

    // `scope { ... }`: a block that waits for the tasks spawned in it.
    scope_expression: ($) =>
      prec.dynamic(1, seq('scope', field('body', $.block))),

    throw_expression: ($) =>
      prec.right(seq('throw', field('value', $._expression))),

    return_expression: ($) =>
      prec.right(seq('return', optional(field('value', $._expression)))),

    break_expression: (_) => prec.right('break'),

    continue_expression: (_) => prec.right('continue'),

    // What a match arm or a type annotation checks. A bare name is a type here.
    _pattern: ($) => choice($.union_pattern, $._pattern_atom),

    // The innermost pattern takes the alternatives: in `own x: A | B` both are
    // types of `x`.
    union_pattern: ($) =>
      prec.right(
        1,
        prec.dynamic(
          1,
          seq($._pattern_atom, repeat1(seq('|', $._pattern_atom))),
        ),
      ),

    _pattern_atom: ($) =>
      choice(
        $.hold_pattern,
        $.wildcard_pattern,
        $.destructure_pattern,
        $.array_pattern,
        $.paren_pattern,
        $.tuple_pattern,
        $.type_pattern,
      ),

    // `own` or `borrow` in front of a whole pattern: every bare name after it is a new
    // variable, in each `|` alternative too.
    hold_pattern: ($) =>
      prec.right(
        prec.dynamic(1, seq(BINDING_WORD, field('pattern', $._bound_pattern))),
      ),

    // Like `_is_pattern`, without a destructure at the top.
    hold_is_pattern: ($) =>
      prec.right(
        prec.dynamic(
          1,
          seq(
            BINDING_WORD,
            field(
              'pattern',
              choice(
                $.binding_pattern,
                alias($.bound_wildcard_pattern, $.wildcard_pattern),
                alias($.bound_array_pattern, $.array_pattern),
                alias($.bound_paren_pattern, $.paren_pattern),
                alias($.bound_tuple_pattern, $.tuple_pattern),
              ),
            ),
          ),
        ),
      ),

    wildcard_pattern: (_) => '_',

    destructure_pattern: ($) =>
      seq(field('type', dottedName($)), '{', commaSep($.field_pattern), '}'),

    field_pattern: ($) =>
      seq(
        field('name', name($, $.property_identifier)),
        optional(seq(':', field('pattern', $._pattern))),
      ),

    array_pattern: ($) =>
      prec.right(
        seq(
          '[',
          commaSep(choice($._pattern, $.rest_pattern)),
          ']',
          optional(seq(':', field('type', $._type))),
        ),
      ),

    rest_pattern: ($) => seq('..', optional($._pattern)),

    paren_pattern: ($) => prec.dynamic(-1, seq('(', $._pattern, ')')),

    tuple_pattern: ($) => tuple($, $._pattern),

    // The same patterns after an `own` or a `borrow`, where a bare name is a variable.
    _bound_pattern: ($) =>
      choice(alias($.bound_union_pattern, $.union_pattern), $._bound_atom),

    bound_union_pattern: ($) =>
      prec.right(
        1,
        prec.dynamic(1, seq($._bound_atom, repeat1(seq('|', $._bound_atom)))),
      ),

    _bound_atom: ($) =>
      choice(
        $.binding_pattern,
        alias($.bound_wildcard_pattern, $.wildcard_pattern),
        alias($.bound_destructure_pattern, $.destructure_pattern),
        alias($.bound_array_pattern, $.array_pattern),
        alias($.bound_paren_pattern, $.paren_pattern),
        alias($.bound_tuple_pattern, $.tuple_pattern),
        alias($.bound_type_pattern, $.type_pattern),
      ),

    // In `borrow mut x` and `borrow [a, mut b]` the `mut` is about one name.
    binding_pattern: ($) =>
      prec.right(
        seq(optional('mut'), field('name', name($)), optional($._annotation)),
      ),

    // A type stands after the colon again, so a name there needs its own `own`.
    _annotation: ($) => prec.right(seq(':', field('type', $._pattern))),

    bound_wildcard_pattern: ($) =>
      prec.right(seq('_', optional($._annotation))),

    bound_destructure_pattern: ($) =>
      seq(
        field('type', dottedName($)),
        optional(field('type_arguments', $.type_arguments)),
        '{',
        commaSep(alias($.bound_field_pattern, $.field_pattern)),
        '}',
      ),

    bound_field_pattern: ($) =>
      seq(
        optional('mut'),
        field('name', name($, $.property_identifier)),
        optional(seq(':', field('pattern', $._bound_pattern))),
      ),

    bound_array_pattern: ($) =>
      prec.right(
        seq(
          '[',
          commaSep(
            choice(
              $._bound_pattern,
              alias($.bound_rest_pattern, $.rest_pattern),
            ),
          ),
          ']',
          optional(seq(':', field('type', $._type))),
        ),
      ),

    bound_rest_pattern: ($) => seq('..', optional($._bound_pattern)),

    bound_paren_pattern: ($) => seq('(', $._bound_pattern, ')'),

    bound_tuple_pattern: ($) => tuple($, $._bound_pattern),

    // What can't be a name: `1`, `Color.Red`, `Box<int>`.
    bound_type_pattern: ($) =>
      choice($.literal_type, alias($.bound_type_path, $.type_path)),

    bound_type_path: ($) =>
      prec.right(
        choice(
          seq(
            $.identifier,
            repeat1(seq('.', $.identifier)),
            optional(field('type_arguments', $.type_arguments)),
          ),
          seq($.identifier, field('type_arguments', $.type_arguments)),
        ),
      ),

    type_pattern: ($) => $._type,

    identifier: (_) => token(IDENT_REGEX),

    number: (_) =>
      token(
        choice(
          /[0-9]+n/,
          /[0-9]+\.[0-9]+([eE][+-]?[0-9]+)?/,
          /[0-9]+[eE][+-]?[0-9]+/,
          /[0-9]+/,
        ),
      ),

    // Digits only, so `t.0.1` lexes as two slots rather than the float `0.1`.
    tuple_index: (_) => /[0-9]+/,

    boolean: (_) => choice('true', 'false'),

    null: (_) => 'null',

    string: (_) => token(seq('"', repeat(choice(/[^"\\]/, /\\./)), '"')),

    byte_string: (_) => token(seq('b"', repeat(choice(/[^"\\]/, /\\./)), '"')),

    // Raw string `r"..."`: the body is verbatim, but a backslash keeps the
    // next character (including `"`) from closing the literal.
    raw_quoted_string: (_) =>
      token(seq('r"', repeat(choice(/[^"\\]/, /\\./)), '"')),

    backtick_string: ($) =>
      choice(backtickString($, 1), backtickString($, 2), backtickString($, 3)),

    tagged_template: ($) =>
      prec(
        PREC.CALL,
        seq(
          field('tag', choice($.identifier, $.member_expression)),
          field('template', alias($._tagged_string, $.backtick_string)),
        ),
      ),

    _tagged_string: ($) =>
      choice(
        backtickString($, 1, token.immediate),
        backtickString($, 2, token.immediate),
        backtickString($, 3, token.immediate),
      ),

    escape_sequence: (_) => token(prec(2, /\\./)),

    interpolation: ($) =>
      seq(
        '${',
        choice(
          repeat1($._statement),
          $.template_for_open,
          $.template_if_open,
          $.template_else_if,
          alias('else', $.template_else),
          alias('endif', $.template_endif),
          alias('endfor', $.template_endfor),
        ),
        '}',
      ),

    template_for_open: ($) =>
      seq(
        'for',
        '(',
        BINDING_WORD,
        field('pattern', $._bound_pattern),
        'in',
        field('iterable', $._expression),
        ')',
      ),

    template_if_open: ($) =>
      seq('if', field('condition', $.parenthesized_expression)),

    template_else_if: ($) =>
      seq('else', 'if', field('condition', $.parenthesized_expression)),

    comment: (_) => token(seq('//', /[^\n]*/)),

    block_comment: (_) => token(seq('/*', /[^*]*\*+([^/*][^*]*\*+)*/, '/')),
  },
});
