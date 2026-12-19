import { html, nothing, type TemplateResult } from 'lit';
import {
  countNodes,
  type Links,
  type Side,
  type SymbolState,
  stateOf,
  type TreeNode,
} from './types';

function segmentsFor(
  side: Side,
): ReadonlyArray<readonly [SymbolState, string, string]> {
  const shared = [
    ['match', side === 'ts' ? 'seg-baml' : 'seg-ts', 'in both'],
    ['divergent', 'seg-striped', 'in both, reached differently'],
  ] as const;
  return side === 'ts'
    ? [
        ...shared,
        ['none', 'seg-ts', 'no BAML counterpart'],
        ['unnecessary', 'seg-unnecessary', 'unnecessary in BAML'],
        ['unjudged', 'seg-unjudged', 'not yet judged'],
      ]
    : [...shared, ['unjudged', 'seg-baml', 'no judgement names it']];
}

export function tally(
  nodes: TreeNode[],
  links: Links,
  side: Side,
): Record<SymbolState, number> {
  const counts: Record<SymbolState, number> = {
    divergent: 0,
    match: 0,
    none: 0,
    unjudged: 0,
    unnecessary: 0,
  };
  const walk = (subtree: TreeNode[]) => {
    for (const node of subtree) {
      counts[stateOf(links, side, node.index)] += 1;
      walk(node.children);
    }
  };
  walk(nodes);
  return counts;
}

export function compositionBar(
  nodes: TreeNode[],
  links: Links,
  side: Side,
  scale: number,
  size: 'group' | 'row',
): TemplateResult {
  const counts = tally(nodes, links, side);
  const total = countNodes(nodes);
  const share = scale > 0 ? (total / scale) * 100 : 0;
  const track = size === 'group' ? 'w-40' : 'w-24';
  const height = size === 'group' ? 'h-2' : 'h-1.5';
  return html`<span class="flex shrink-0 items-center gap-2">
    <span class="w-10 text-right text-xs text-zinc-500 tabular-nums">${total}</span>
    <span class="flex ${track} self-center"
      ><span
        class="flex ${height} overflow-hidden rounded-full"
        style=${`width: ${Math.max(share, 1.5)}%`}
        >${segmentsFor(side).map(([state, cls, label]) =>
          counts[state] === 0
            ? nothing
            : html`<span
                class=${cls}
                style=${`flex: ${counts[state]}`}
                title=${`${counts[state]} ${label}`}
              ></span>`,
        )}</span
      ></span
    >
  </span>`;
}

export function rowScaleOf(groups: Array<[string, TreeNode[]]>): number {
  let largest = 0;
  const walk = (nodes: TreeNode[]) => {
    for (const node of nodes) {
      if (node.children.length > 0) {
        largest = Math.max(largest, countNodes(node.children));
      }
      walk(node.children);
    }
  };
  for (const [, members] of groups) walk(members);
  return largest;
}
