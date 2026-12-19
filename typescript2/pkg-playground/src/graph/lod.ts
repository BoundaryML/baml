import type { WorkflowEdge, WorkflowNode } from './types';

export function computeNodeDepths(
  nodes: Pick<WorkflowNode, 'id' | 'parentId'>[],
): Map<string, number> {
  const parentOf = new Map<string, string | undefined>();
  for (const n of nodes) parentOf.set(n.id, n.parentId ?? undefined);

  const depth = new Map<string, number>();
  const resolve = (id: string, seen: Set<string>): number => {
    const cached = depth.get(id);
    if (cached != null) return cached;
    const parent = parentOf.get(id);
    const d =
      parent == null || !parentOf.has(parent) || seen.has(id)
        ? 0
        : resolve(parent, new Set(seen).add(id)) + 1;
    depth.set(id, d);
    return d;
  };
  for (const n of nodes) resolve(n.id, new Set());
  return depth;
}

export function maxNodeDepth(nodes: Pick<WorkflowNode, 'id' | 'parentId'>[]): number {
  let max = 0;
  for (const d of computeNodeDepths(nodes).values()) max = Math.max(max, d);
  return max;
}

export function zoomToRevealDepth(
  zoom: number,
  maxDepth: number,
  zoomLo = 0.5,
  zoomHi = 1.4,
): number {
  if (maxDepth <= 1) return maxDepth;
  if (zoom <= zoomLo) return 1;
  if (zoom >= zoomHi) return maxDepth;
  const t = (zoom - zoomLo) / (zoomHi - zoomLo);
  const depth = 1 + Math.round(t * (maxDepth - 1));
  return Math.min(maxDepth, Math.max(1, depth));
}

export interface LodOptions {
  revealDepth: number;
  expanded?: ReadonlySet<string>;
}

const EMPTY_SET: ReadonlySet<string> = new Set();

export function depthScale(depth: number): number {
  return Math.max(0.7, 1 - Math.max(0, depth) * 0.1);
}

export function applyLevelOfDetail(
  nodes: WorkflowNode[],
  edges: WorkflowEdge[],
  options: LodOptions,
): { nodes: WorkflowNode[]; edges: WorkflowEdge[] } {
  const { revealDepth, expanded = EMPTY_SET } = options;
  if (!Number.isFinite(revealDepth) && expanded.size === 0) {
    return { nodes, edges };
  }

  const depth = computeNodeDepths(nodes);
  const byId = new Map(nodes.map((n) => [n.id, n]));

  const isOpen = (id: string) =>
    (depth.get(id) ?? 0) < revealDepth || expanded.has(id);

  const visibleMemo = new Map<string, boolean>();
  const isVisible = (id: string): boolean => {
    const cached = visibleMemo.get(id);
    if (cached != null) return cached;
    const parent = byId.get(id)?.parentId;
    let v: boolean;
    if (parent == null || !byId.has(parent)) {
      v = true;
    } else {
      visibleMemo.set(id, true);
      v = isVisible(parent) && isOpen(parent);
    }
    visibleMemo.set(id, v);
    return v;
  };

  const resolveVisible = (id: string): string => {
    let cur: string | undefined = id;
    let guard = 0;
    while (cur != null && !isVisible(cur) && guard++ < 10_000) {
      cur = byId.get(cur)?.parentId;
    }
    return cur ?? id;
  };

  const hiddenCount = new Map<string, number>();
  for (const n of nodes) {
    if (isVisible(n.id)) continue;
    const boundary = resolveVisible(n.id);
    hiddenCount.set(boundary, (hiddenCount.get(boundary) ?? 0) + 1);
  }

  const outNodes: WorkflowNode[] = [];
  for (const n of nodes) {
    if (!isVisible(n.id)) continue;
    const d = depth.get(n.id) ?? 0;
    const hidden = hiddenCount.get(n.id) ?? 0;
    if (n.type === 'group' && hidden > 0) {
      outNodes.push({
        ...n,
        type: 'base',
        data: { ...n.data, depth: d, collapsed: true, collapsedCount: hidden },
      });
    } else if (n.type === 'group' && expanded.has(n.id)) {
      outNodes.push({ ...n, data: { ...n.data, depth: d, expanded: true } });
    } else {
      outNodes.push({ ...n, data: { ...n.data, depth: d } });
    }
  }

  const seen = new Set<string>();
  const outEdges: WorkflowEdge[] = [];
  for (const e of edges) {
    const source = resolveVisible(e.source);
    const target = resolveVisible(e.target);
    if (source === target) continue;
    const key = `${source}\0${target}`;
    if (seen.has(key)) continue;
    seen.add(key);
    outEdges.push({ ...e, source, target });
  }

  return { nodes: outNodes, edges: outEdges };
}
