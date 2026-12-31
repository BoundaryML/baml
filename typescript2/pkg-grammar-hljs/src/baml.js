/*
Language: BAML
Description: BAML is a language for building reliable LLM functions (BoundaryML).
Website: https://www.boundaryml.com
Category: misc
*/

/*
highlight.js third-party language definition for BAML.

Single source of truth: typescript2/pkg-grammar-hljs/src/baml.js in the BAML
monorepo (https://github.com/BoundaryML/baml). The keyword lists and literal
forms below are derived from the real lexer
(baml_language/crates/baml_syntax/src/token.rs) and the TextMate
grammar (typescript2/pkg-grammar/src/baml.ts).

Notable BAML shapes this definition covers:
  - declaration blocks: class / enum / interface / function / test /
    testset / type
  - backtick strings `...` (1-3 tick levels) with ${ ... } interpolation
  - byte strings b"..." with \xHH escapes, raw strings r"..."
  - string escapes, matching the compiler
  - `own` / `borrow` / `global` / `type` as keywords only where they start a
    binding, and `mut` / `lends` / `drop` / ... only where they say something
    about what follows
  - attributes @name(...) as meta
  - env.VAR environment references
  - int / float / bigint (42n) numeric literals

No `illegal` patterns are used; `result.illegal` is always
false for this language.
*/

/** @type {import('highlight.js').LanguageFn} */
export default function baml(hljs) {
  // Identifier as the BAML lexer defines its `Word` token
  // (baml_syntax/src/token.rs): first char is a letter or underscore,
  // continuation chars add digits and hyphens (`gpt-4o` is one identifier).
  // Names may be joined by `$` into segments (`ExtractResume$render_prompt`),
  // and a leading `$` marks the special $-prefixed form (`$stream`).
  const IDENT = /\$?[A-Za-z_][A-Za-z0-9_-]*(?:\$[A-Za-z_][A-Za-z0-9_-]*)*/;

  const KEYWORDS = {
    // Keywords are plain words, but identifiers may contain hyphens and
    // $-joined segments; matching the full lexer Word shape here keeps
    // `catch-all-handler`, `gpt-4o`, `for$each`, or `$stream` from being read
    // as a keyword plus trailing junk (keywords themselves contain no `-`/`$`,
    // so real keywords still match exactly).
    $pattern: /\$?[A-Za-z_][A-Za-z0-9_-]*(?:\$[A-Za-z_][A-Za-z0-9_-]*)*/,
    built_in: ['env', 'root', 'baml'],
    keyword: [
      'class',
      'enum',
      'interface',
      'implements',
      'implement',
      'extends',
      'requires',
      'function',
      'test',
      'testset|3',
      'if',
      'else',
      'for',
      'while',
      'in',
      'break',
      'continue',
      'return',
      'throw',
      'match',
      'catch',
      'catch_all|3',
      'throws',
      'spawn|2',
      'macro',
      'await',
      'defer|2',
      'is',
      'as',
      'upcast',
      'with',
    ],
    literal: ['true', 'false', 'null'],
    type: [
      'int',
      'float',
      'bigint',
      'string',
      'bool',
      'image',
      'audio',
      'map',
      'json',
      'unknown',
      'never',
      'Self',
    ],
    'variable.language': ['self', '_'],
  };

  // Escapes, matching the compiler (baml_base::escape). Every literal kind
  // shares one set; strings add ASCII \xHH and \uHHHH / \u{H...}, byte strings
  // take any \xHH. Any other backslash pair is a compile error: it is consumed
  // without a scope (no `illegal`, see above) so it stays plain string text.
  const STRING_ESCAPE = {
    match:
      /\\(?:[ntr0bf"\\'/`$]|x[0-7][0-9A-Fa-f]|u(?:[0-9A-Fa-f]{4}|\{[0-9A-Fa-f](?:_?[0-9A-Fa-f])*\}))/,
    relevance: 0,
    scope: 'char.escape',
  };
  const BYTE_ESCAPE = {
    match: /\\(?:[ntr0bf"\\'/`$]|x[0-9A-Fa-f]{2})/,
    relevance: 0,
    scope: 'char.escape',
  };
  const OTHER_BACKSLASH = { match: /\\./, relevance: 0 };

  const BYTE_STRING = {
    begin: /\bb"/,
    contains: [BYTE_ESCAPE, OTHER_BACKSLASH],
    end: /"/,
    scope: 'string',
  };

  // Raw string: r"...". The body is verbatim, but a backslash keeps the next
  // character (including `"`) from closing the literal.
  const RAW_QUOTED_STRING = {
    begin: /\br"/,
    contains: [OTHER_BACKSLASH],
    end: /"/,
    scope: 'string',
  };

  const QUOTED_STRING = {
    begin: /"/,
    contains: [STRING_ESCAPE, OTHER_BACKSLASH],
    end: /"/,
    relevance: 0,
    scope: 'string',
  };

  // ${ ... } interpolation inside backtick strings. The interpolated
  // expression may itself contain braces (`${if ok { "x" } else { "y" }}`), so
  // a self-recursive brace-tracking mode keeps the interpolation open until
  // its own balancing `}`. `contains` for both is filled in below (after the
  // modes they reference exist).
  const NESTED_BRACES = {
    begin: /\{/,
    contains: [],
    end: /\}/,
    keywords: KEYWORDS,
  };

  const SUBST = {
    begin: /\$\{/,
    contains: [],
    end: /\}/,
    keywords: KEYWORDS,
    scope: 'subst',
  };

  const backtickString = (ticks) => {
    const t = '`'.repeat(ticks);
    return {
      begin: t,
      contains: [STRING_ESCAPE, OTHER_BACKSLASH, SUBST],
      end: t,
      scope: 'string',
    };
  };
  const BACKTICK_STRINGS = [
    backtickString(3),
    backtickString(2),
    backtickString(1),
  ];

  // bigint (42n) before float (1.5, 1e10, 1.5e-3) before integer, mirroring the
  // lexer's ordering. No leading-dot floats in BAML (`.5` is not a float).
  const NUMBER = {
    relevance: 0,
    scope: 'number',
    variants: [
      { match: /\b\d+n/ },
      { match: /\b\d+(?:\.\d+)?[eE][+-]?\d+/ },
      { match: /\b\d+\.\d+/ },
      { match: /\b\d+\b/ },
    ],
  };

  // Tuple slots (`t.0`, `t?.1`) are member names, left unscoped like fields.
  // `t.0.1` is two slots; the lookbehind keeps a range's `..2` a number.
  const TUPLE_SLOT = {
    match: /(?<!\.)\.\d+\b/,
    relevance: 0,
  };

  const ATTRIBUTE = {
    match: /@\$?[A-Za-z_][A-Za-z0-9_-]*(?:\.[A-Za-z_][A-Za-z0-9_-]*)*/,
    relevance: 0,
    scope: 'meta',
  };

  const ENV_VAR = {
    match: [/\benv\b/, /\./, IDENT],
    scope: { 1: 'built_in', 3: 'variable.constant' },
  };

  const TYPE_DECL = {
    match: [/\b(?:class|enum|interface)\b/, /\s+/, IDENT],
    scope: { 1: 'keyword', 3: 'title.class' },
  };

  // `own`, `borrow`, `global` and `type` are names unless a name follows them;
  // `own` and `borrow` also start a binding before a `(…)` or `[…]` that a
  // binding can go on after.
  // The words here can't be a name.
  const RESERVED =
    /(?:class|enum|interface|implement|extends|requires|function|test|testset|if|else|for|while|let|in|break|continue|return|throw|match|catch|catch_all|spawn|await|defer|is)(?![\w$-])/
      .source;
  const NAME = `(?!${RESERVED})${IDENT.source}`;
  const WORD_START = /(?<![\w$-])/.source;
  // A name that doesn't go on with the expression before it, as in `own as T`.
  const OPERAND = `(?!as(?![\\w$-]))${NAME}`;

  // Up to three groups in each other.
  const group = (open, close) => {
    const other = `[^${open}${close}]`;
    let inner = `${other}*`;
    for (let depth = 0; depth < 3; depth++) {
      inner = `(?:${other}|${open}${inner}${close})*`;
    }
    return open + inner + close;
  };
  const GROUP = `(?:${group('\\(', '\\)')}|${group('\\[', '\\]')})`;

  // A language definition doesn't know patterns from expressions, so before a
  // `,`, a close or a `|` the space decides: `own (a)` binds, `own(a)` calls.
  // `own[] =>` checks a type. In `borrow mut = c` the variable is named `mut`.
  const BINDING = {
    match: new RegExp(
      `${WORD_START}(?:own|borrow(?:\\s+mut(?=\\s+${NAME}|\\s*[(\\[]))?)(?!\\s*\\[\\s*\\]\\s*=>)(?=${[
        `\\s+${OPERAND}`,
        /\s+as\s*(?::|in\b|=(?![=>]))/.source,
        `\\s*${GROUP}\\s*(?::|in\\b|if\\b|=(?!=))`,
        `\\s+${GROUP}\\s*(?:->|[,)\\]}]|\\|(?!\\|))`,
      ].join('|')})`,
    ),
    scope: 'keyword',
  };

  // Words about what comes right after them, on the same line: `mut self`,
  // `mut (int) -> void`, `drop x`. They are names elsewhere, so `drop(x)` and
  // `mut + 1` read one.
  const OWNERSHIP = {
    match: new RegExp(
      `${WORD_START}(?:${[
        `(?:mut|drop|lend|binding_lifetime)(?=[ \\t]+${OPERAND})`,
        `(?:mut|once)(?=[ \\t]*${GROUP}\\s*->)`,
        `mut(?=[ \\t]+${GROUP}\\s*[,)])`,
        /last(?=[ \t]+self(?![\w$-]))/.source,
      ].join('|')})`,
    ),
    scope: 'keyword',
  };

  // `lends { a }` and `lends mut { a }` after a return type. After `->` the word
  // is the type itself, unless a closure's body comes after the list.
  const LENDS = {
    match: new RegExp(
      `${WORD_START}(?:${[
        /(?<!(?:->|[=([{},;:|]|\b(?:return|is|in|if|for|match|throws|requires|implements?))\s*)/
          .source + /lends(?:\s*mut)?(?=\s*\{)/.source,
        /(?<=->\s*)lends(?:\s*mut)?(?=\s*\{[^{}]*\}\s*(?:\{|\||throws\b))/
          .source,
      ].join('|')})`,
    ),
    scope: 'keyword',
  };

  const GLOBAL = {
    match: new RegExp(`${WORD_START}global(?=\\s+${NAME})`),
    scope: 'keyword',
  };

  // An alias, or a type bound in a body.
  const TYPE_BINDING = {
    match: [new RegExp(`${WORD_START}type`), /\s+/, new RegExp(NAME)],
    scope: { 1: 'keyword', 3: 'title.class' },
  };

  const FUNCTION_DECL = {
    match: [/\bfunction\b/, /\s+/, IDENT],
    scope: { 1: 'keyword', 3: 'title.function' },
  };

  const NAMED_BLOCK_DECL = {
    match: [/\b(?:testset|test)\b/, /\s+/, IDENT],
    scope: { 1: 'keyword', 3: 'title' },
  };

  const ARROW = {
    match: /->|=>/,
    relevance: 0,
    scope: 'operator',
  };

  const INTERPOLATION_CONTAINS = [
    hljs.C_LINE_COMMENT_MODE,
    hljs.C_BLOCK_COMMENT_MODE,
    BYTE_STRING,
    RAW_QUOTED_STRING,
    QUOTED_STRING,
    TYPE_BINDING,
    BINDING,
    OWNERSHIP,
    LENDS,
    TUPLE_SLOT,
    NUMBER,
    ENV_VAR,
    NESTED_BRACES,
  ];

  NESTED_BRACES.contains = INTERPOLATION_CONTAINS;
  SUBST.contains = INTERPOLATION_CONTAINS;

  return {
    aliases: ['baml'],
    contains: [
      hljs.C_LINE_COMMENT_MODE,
      hljs.C_BLOCK_COMMENT_MODE,
      BYTE_STRING,
      RAW_QUOTED_STRING,
      ...BACKTICK_STRINGS,
      QUOTED_STRING,
      TYPE_DECL,
      TYPE_BINDING,
      BINDING,
      OWNERSHIP,
      LENDS,
      GLOBAL,
      FUNCTION_DECL,
      NAMED_BLOCK_DECL,
      ATTRIBUTE,
      ENV_VAR,
      TUPLE_SLOT,
      NUMBER,
      ARROW,
    ],
    keywords: KEYWORDS,
    name: 'BAML',
  };
}
