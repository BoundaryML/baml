import type { Code, Root } from 'mdast';
import type { Plugin } from 'unified';
import { visit } from 'unist-util-visit';

const remarkCodeMetadata: Plugin<[], Root> = () => {
  return (tree) => {
    visit(tree, 'code', (node: Code) => {
      if (!node.meta) return;

      const filenameMatch = node.meta.match(/filename="([^"]*)"/);
      if (filenameMatch) {
        node.data = node.data || {};
        node.data.hProperties = node.data.hProperties || {};
        node.data.hProperties.filename = filenameMatch[1];
      }
    });
  };
};

export default remarkCodeMetadata;
