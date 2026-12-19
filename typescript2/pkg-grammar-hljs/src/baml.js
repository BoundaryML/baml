export default function baml(hljs) {
  const IDENT = /\$?[A-Za-z_][A-Za-z0-9_-]*(?:\$[A-Za-z_][A-Za-z0-9_-]*)*/;

  const KEYWORDS = {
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
      'client',
      'generator',
      'test',
      'testset|3',
      'retry_policy|10',
      'template_string|10',
      'type_builder|10',
      'type',
      'if',
      'else',
      'for',
      'while',
      'let',
      'const',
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
      'await',
      'defer|2',
      'watch|2',
      'instanceof',
      'is',
      'dynamic',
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

  const JINJA_KEYWORDS = {
    $pattern: /[A-Za-z_][A-Za-z0-9_]*/,
    built_in: ['ctx', 'env', '_'],
    keyword: [
      'for',
      'endfor',
      'if',
      'elif',
      'else',
      'endif',
      'in',
      'set',
      'and',
      'or',
      'not',
      'filter',
      'endfilter',
      'macro',
      'endmacro',
      'raw',
      'endraw',
    ],
    literal: ['true', 'false', 'null'],
  };

  const JINJA_INNER_STRING = {
    scope: 'string',
    variants: [
      { begin: /"/, end: /"/ },
      { begin: /'/, end: /'/ },
    ],
  };

  const JINJA_NUMBER = {
    match: /\b\d+(?:\.\d+)?\b/,
    relevance: 0,
    scope: 'number',
  };

  const JINJA_COMMENT = {
    begin: /\{#/,
    end: /#\}/,
    scope: 'comment',
  };

  const JINJA_EXPRESSION = {
    begin: /\{\{/,
    contains: [JINJA_INNER_STRING, JINJA_NUMBER],
    end: /\}\}/,
    keywords: JINJA_KEYWORDS,
    scope: 'template-variable',
  };

  const JINJA_TAG = {
    begin: /\{%/,
    contains: [JINJA_INNER_STRING, JINJA_NUMBER],
    end: /%\}/,
    keywords: JINJA_KEYWORDS,
    scope: 'template-tag',
  };

  const JINJA_MODES = [JINJA_COMMENT, JINJA_TAG, JINJA_EXPRESSION];

  const rawString = (hashes) => {
    const h = '#'.repeat(hashes);
    return {
      begin: h + '"',
      contains: JINJA_MODES,
      end: '"' + h,
      relevance: 5,
      scope: 'string',
    };
  };
  const RAW_STRINGS = [rawString(3), rawString(2), rawString(1)];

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

  const RAW_QUOTED_STRING = {
    begin: /\br"/,
    contains: [OTHER_BACKSLASH],
    end: /"/,
    scope: 'string',
  };

  const QUOTED_STRING = {
    begin: /"/,
    contains: [STRING_ESCAPE, OTHER_BACKSLASH, ...JINJA_MODES],
    end: /"/,
    relevance: 0,
    scope: 'string',
  };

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

  const TUPLE_SLOT = {
    match: /(?<!\.)\.\d+\b/,
    relevance: 0,
  };

  const ATTRIBUTE = {
    scope: 'meta',
    variants: [
      {
        match: /@@\$?[A-Za-z_][A-Za-z0-9_-]*(?:\.[A-Za-z_][A-Za-z0-9_-]*)*/,
        relevance: 5,
      },
      {
        match: /@\$?[A-Za-z_][A-Za-z0-9_-]*(?:\.[A-Za-z_][A-Za-z0-9_-]*)*/,
        relevance: 0,
      },
    ],
  };

  const ENV_VAR = {
    match: [/\benv\b/, /\./, IDENT],
    scope: { 1: 'built_in', 3: 'variable.constant' },
  };

  const CLIENT_LLM_DECL = {
    match: [/\bclient\b/, /\s*<\s*/, IDENT, /\s*>\s*/, IDENT],
    relevance: 10,
    scope: { 1: 'keyword', 3: 'type', 5: 'title.class' },
  };

  const CLIENT_DECL = {
    match: [/\bclient\b/, /\s+/, IDENT, /(?=\s*\{)/],
    scope: { 1: 'keyword', 3: 'title.class' },
  };

  const TYPE_DECL = {
    match: [/\b(?:class|enum|interface)\b/, /\s+/, IDENT],
    scope: { 1: 'keyword', 3: 'title.class' },
  };

  const TYPE_ALIAS_DECL = {
    match: [/\btype\b/, /\s+/, IDENT],
    scope: { 1: 'keyword', 3: 'title.class' },
  };

  const FUNCTION_DECL = {
    match: [/\bfunction\b/, /\s+/, IDENT],
    scope: { 1: 'keyword', 3: 'title.function' },
  };

  const TEMPLATE_STRING_DECL = {
    match: [/\btemplate_string\b/, /\s+/, IDENT],
    relevance: 10,
    scope: { 1: 'keyword', 3: 'title.function' },
  };

  const NAMED_BLOCK_DECL = {
    match: [/\b(?:retry_policy|generator|testset|test)\b/, /\s+/, IDENT],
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
      ...RAW_STRINGS,
      BYTE_STRING,
      RAW_QUOTED_STRING,
      ...BACKTICK_STRINGS,
      QUOTED_STRING,
      CLIENT_LLM_DECL,
      CLIENT_DECL,
      TYPE_DECL,
      TYPE_ALIAS_DECL,
      FUNCTION_DECL,
      TEMPLATE_STRING_DECL,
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
