export type SplitDirection = 'horizontal' | 'vertical'

export interface LeafNode {
  type: 'leaf'
  paneId: string
  terminalId: string
}

export interface SplitNode {
  type: 'split'
  splitId: string
  direction: SplitDirection // horizontal = side-by-side (left | right), vertical = stacked (top / bottom)
  ratio: number // 0.15 .. 0.85
  first: PaneNode
  second: PaneNode
}

export type PaneNode = LeafNode | SplitNode

let seq = 1
export function nextPaneId(): string {
  seq += 1
  return `pane-${Date.now().toString(36)}-${seq}`
}

export function nextSplitId(): string {
  seq += 1
  return `split-${Date.now().toString(36)}-${seq}`
}

export function collectLeaves(node: PaneNode): LeafNode[] {
  if (node.type === 'leaf') return [node]
  return [...collectLeaves(node.first), ...collectLeaves(node.second)]
}

export function findLeafByPaneId(node: PaneNode, paneId: string): LeafNode | null {
  if (node.type === 'leaf') {
    return node.paneId === paneId ? node : null
  }
  return findLeafByPaneId(node.first, paneId) ?? findLeafByPaneId(node.second, paneId)
}

export function splitPaneNode(
  node: PaneNode,
  targetPaneId: string,
  direction: SplitDirection,
  newPaneId: string,
  newTerminalId: string,
): PaneNode {
  if (node.type === 'leaf') {
    if (node.paneId !== targetPaneId) return node
    return {
      type: 'split',
      splitId: nextSplitId(),
      direction,
      ratio: 0.5,
      first: node,
      second: {
        type: 'leaf',
        paneId: newPaneId,
        terminalId: newTerminalId,
      },
    }
  }
  return {
    ...node,
    first: splitPaneNode(node.first, targetPaneId, direction, newPaneId, newTerminalId),
    second: splitPaneNode(node.second, targetPaneId, direction, newPaneId, newTerminalId),
  }
}

export function removePaneNode(node: PaneNode, targetPaneId: string): PaneNode | null {
  if (node.type === 'leaf') {
    return node.paneId === targetPaneId ? null : node
  }
  const first = removePaneNode(node.first, targetPaneId)
  const second = removePaneNode(node.second, targetPaneId)
  if (!first && !second) return null
  if (!first) return second
  if (!second) return first
  return { ...node, first, second }
}

export function updateSplitRatio(node: PaneNode, splitId: string, ratio: number): PaneNode {
  const clamped = Math.max(0.15, Math.min(0.85, ratio))
  if (node.type === 'leaf') return node
  if (node.splitId === splitId) {
    return { ...node, ratio: clamped }
  }
  return {
    ...node,
    first: updateSplitRatio(node.first, splitId, clamped),
    second: updateSplitRatio(node.second, splitId, clamped),
  }
}
