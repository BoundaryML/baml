import type { Root } from 'hast';
import type { Plugin } from 'unified';
import { visit } from 'unist-util-visit';

interface Options {
  tagName?: 'code' | 'pre';
}

const emptyOptions: Options = {};

const rehypePreserveCodeProps: Plugin<[Options?], Root> = (options) => {
  const settings = options || emptyOptions;
  const tagName = settings.tagName || 'pre';

  return (tree) => {
    visit(tree, 'element', (node, index, parent) => {
      if (node.tagName !== 'code') return;

      const meta = node.data?.meta;
      if (typeof meta !== 'string' || !meta) return;

      const filenameMatch = meta.match(/filename="([^"]*)"/);
      if (!filenameMatch) return;

      const filename = filenameMatch[1];

      if (tagName === 'code') {
        node.properties = node.properties || {};
        node.properties.filename = filename;
      } else {
        if (!parent || parent.type !== 'element' || parent.tagName !== 'pre')
          return;

        parent.properties = parent.properties || {};
        parent.properties.filename = filename;

        const langClass = Array.isArray(node.properties?.className)
          ? node.properties.className[0]
          : undefined;

        if (langClass) {
          node.data = node.properties || {};
          node.properties = node.properties || {};
          node.properties.className = [langClass];
        }
      }
    });
  };
};

export default rehypePreserveCodeProps;
