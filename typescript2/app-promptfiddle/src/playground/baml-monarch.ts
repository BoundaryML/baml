import type * as monaco from 'monaco-editor';

export const BAML_LANGUAGE_ID = 'baml';

export const bamlLanguageConfiguration: monaco.languages.LanguageConfiguration = {
  comments: {
    lineComment: '//',
    blockComment: ['/*', '*/'],
  },
  brackets: [
    ['{', '}'],
    ['[', ']'],
    ['(', ')'],
  ],
  autoClosingPairs: [
    { open: '{', close: '}' },
    { open: '[', close: ']' },
    { open: '(', close: ')' },
    { open: '"', close: '"', notIn: ['string'] },
    { open: "'", close: "'", notIn: ['string'] },
  ],
  surroundingPairs: [
    { open: '{', close: '}' },
    { open: '[', close: ']' },
    { open: '(', close: ')' },
    { open: '"', close: '"' },
    { open: "'", close: "'" },
  ],
  folding: {
    markers: {
      start: /^\s*\{/,
      end: /^\s*\}/,
    },
  },
};

export const bamlMonarchLanguage: monaco.languages.IMonarchLanguage = {
  defaultToken: '',
  tokenPostfix: '.baml',

  keywords: [
    'function', 'class', 'enum', 'client', 'generator', 'test',
    'retry_policy', 'template_string', 'type_builder',
    'if', 'else', 'for', 'while', 'let', 'in',
    'break', 'continue', 'return', 'match', 'assert',
    'watch', 'instanceof', 'env', 'dynamic',
    'true', 'false', 'null',
  ],

  typeKeywords: [
    'int', 'float', 'string', 'bool', 'null', 'image', 'audio',
  ],

  operators: [
    '=', '==', '!=', '<', '>', '<=', '>=',
    '+', '-', '*', '/',
    '&&', '||', '!',
    '->', '=>', '|', '?', '.',
    '@@', '@',
  ],

  symbols: /[=><!~?:&|+\-*/^%@#]+/,

  escapes: /\\(?:[abfnrtv\\"']|x[0-9A-Fa-f]{1,4}|u[0-9A-Fa-f]{4}|U[0-9A-Fa-f]{8})/,

  tokenizer: {
    root: [
      [/\/\/.*$/, 'comment'],
      [/\/\*/, 'comment', '@blockComment'],

      [/#+/, { token: 'string.delim', next: '@rawStringPrefix' }],

      [/@@[a-zA-Z_]\w*/, 'annotation'],
      [/@[a-zA-Z_]\w*/, 'annotation'],

      [/\{\{/, { token: 'delimiter.bracket', next: '@interpolation' }],

      [/[a-zA-Z_]\w*/, {
        cases: {
          '@keywords': 'keyword',
          '@typeKeywords': 'type',
          '@default': 'identifier',
        },
      }],

      [/\$[a-zA-Z_]\w*/, 'variable.predefined'],

      [/\d*\.\d+([eE][-+]?\d+)?/, 'number.float'],
      [/\d+/, 'number'],

      [/"/, 'string', '@string'],

      [/[ \t\r\n]+/, 'white'],

      [/[{}()[\]]/, '@brackets'],
      [/->/, 'operator'],
      [/=>/, 'operator'],
      [/@symbols/, {
        cases: {
          '@operators': 'operator',
          '@default': '',
        },
      }],

      [/[;,]/, 'delimiter'],
    ],

    blockComment: [
      [/[^/*]+/, 'comment'],
      [/\*\//, 'comment', '@pop'],
      [/[/*]/, 'comment'],
    ],

    string: [
      [/[^\\"]+/, 'string'],
      [/@escapes/, 'string.escape'],
      [/\\./, 'string.escape.invalid'],
      [/"/, 'string', '@pop'],
    ],

    rawStringPrefix: [
      [/"/, { token: 'string.delim', next: '@rawStringBody' }],
      [/./, { token: 'delimiter', next: '@pop', goBack: 1 }],
    ],

    rawStringBody: [
      [/\{\{/, { token: 'delimiter.bracket', next: '@interpolation' }],
      [/"#+/, { token: 'string.delim', next: '@popall' }],
      [/[^"{}]+/, 'string'],
      [/./, 'string'],
    ],

    interpolation: [
      [/\}\}/, { token: 'delimiter.bracket', next: '@pop' }],
      [/[a-zA-Z_]\w*/, {
        cases: {
          '@keywords': 'keyword',
          '@default': 'identifier',
        },
      }],
      [/\./, 'delimiter'],
      [/[ \t\r\n]+/, 'white'],
      [/./, ''],
    ],
  },
};
