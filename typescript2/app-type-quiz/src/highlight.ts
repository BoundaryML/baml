import baml from '@b/pkg-grammar-hljs';
import hljs from 'highlight.js/lib/core';

hljs.registerLanguage('baml', baml);

export function highlight(source: string): string {
  return hljs.highlight(source, { ignoreIllegals: true, language: 'baml' })
    .value;
}
