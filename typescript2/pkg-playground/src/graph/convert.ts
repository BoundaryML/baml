import type { ControlFlowGraph, CfgNodeType } from '../worker-protocol';
import type {
  GraphNode,
  GraphEdge,
  GraphNodeType,
  WorkflowNode,
  WorkflowEdge,
} from './types';
import { getMarkerColors } from './edges/Marker';

export function cfgToGraphNodes(cfg: ControlFlowGraph): {
  nodes: GraphNode[];
  edges: GraphEdge[];
} {
  const nodes: GraphNode[] = [];
  const edges: GraphEdge[] = [];

  for (const [idStr, node] of Object.entries(cfg.nodes)) {
    nodes.push({
      id: idStr,
      label: node.label,
      type: cfgNodeTypeToGraphType(node.nodeType),
      parent: node.parentNodeId != null ? String(node.parentNodeId) : null,
      metadata: {
        logFilterKey: node.logFilterKey,
        sourceExpr: node.sourceExpr,
        sourceSpan: node.sourceSpan,
        isContainer: node.isContainer,
        llmClient: node.llmClient,
        calleeName: node.calleeName,
      },
    });
  }

  for (const edgeList of Object.values(cfg.edgesBySrc)) {
    for (const edge of edgeList) {
      edges.push({
        source: String(edge.src),
        target: String(edge.dst),
        label: edge.label,
      });
    }
  }

  return { nodes, edges };
}

function cfgNodeTypeToGraphType(nt: CfgNodeType): GraphNodeType {
  switch (nt) {
    case 'functionRoot':
      return 'function';
    case 'llmFunction':
      return 'llm_function';
    case 'headerContextEnter':
      return 'header';
    case 'branchGroup':
      return 'conditional';
    case 'branchArm':
      return 'scope';
    case 'loop':
      return 'loop';
    case 'otherScope':
      return 'scope';
    case 'return':
      return 'return';
  }
}

export function graphToReactflow(
  graphNodes: GraphNode[],
  graphEdges: GraphEdge[],
): { nodes: WorkflowNode[]; edges: WorkflowEdge[] } {
  const nodeMap = new Map(graphNodes.map((n) => [n.id, n]));

  const nodes: WorkflowNode[] = graphNodes.map((gn) => {
    const isGroup = gn.metadata.isContainer;

    let parentId: string | undefined;
    if (gn.parent) {
      const parentNode = nodeMap.get(gn.parent);
      if (parentNode?.metadata.isContainer) {
        parentId = gn.parent;
      }
    }

    return {
      id: gn.id,
      type: isGroup ? 'group' : graphTypeToReactflowType(gn.type),
      position: { x: 0, y: 0 },
      data: {
        label: gn.label,
        graphNodeType: gn.type,
        executionState: 'not-started' as const,
        selected: false,
        logFilterKey: gn.metadata.logFilterKey,
        llmClient: gn.metadata.llmClient,
      },
      ...(parentId ? { parentId } : {}),
    } as WorkflowNode;
  });

  const edges: WorkflowEdge[] = graphEdges.map((e, i) => ({
    id: `e-${e.source}-${e.target}-${i}`,
    source: e.source,
    target: e.target,
    type: 'base',
    data: { label: e.label },
  }));

  const edgesBySource = new Map<string, WorkflowEdge[]>();
  for (const edge of edges) {
    const list = edgesBySource.get(edge.source) ?? [];
    list.push(edge);
    edgesBySource.set(edge.source, list);
  }

  const colors = getMarkerColors();

  for (const [, siblings] of edgesBySource) {
    const siblingCount = siblings.length;
    siblings.forEach((edge, idx) => {
      const rawLabel = edge.data?.label;
      edge.data = {
        ...edge.data,
        color: computeEdgeColor(colors, rawLabel, siblingCount, idx),
      };
    });
  }

  return { nodes, edges };
}

function computeEdgeColor(
  colors: ReturnType<typeof getMarkerColors>,
  label: string | undefined,
  siblingCount: number,
  siblingIndex: number,
): string {
  if (!label) return colors.base;

  if (siblingCount === 2) {
    return /^(else|default)$/i.test(label) ? colors.no : colors.yes;
  }

  if (siblingCount > 2) {
    return colors.colors[siblingIndex % colors.colors.length]!;
  }

  return colors.base;
}

function graphTypeToReactflowType(gt: GraphNodeType): string {
  switch (gt) {
    case 'function':
      return 'base';
    case 'llm_function':
      return 'llm';
    case 'conditional':
      return 'diamond';
    case 'loop':
      return 'hexagon';
    case 'scope':
      return 'base';
    case 'header':
      return 'base';
    case 'return':
      return 'base';
  }
}
