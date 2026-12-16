import type { LayerNode } from "./bindings";

/** Where a dragged row is dropped relative to the row under the pointer. */
export type DropPosition = "above" | "below" | "inside";

export interface DropTarget {
  newParent: string;
  /** Position among the new parent's children after the dragged node is removed. */
  index: number;
}

/**
 * Rows in display order: the topmost layer of each sibling group comes first (reverse of
 * scene-graph order), children directly below their parent. Collapsed subtrees are hidden.
 */
export function visibleRows(rows: LayerNode[], collapsed: ReadonlySet<string>): LayerNode[] {
  const byParent = new Map<string, LayerNode[]>();
  const ids = new Set(rows.map((r) => r.id));
  const top: LayerNode[] = [];
  for (const r of rows) {
    if (ids.has(r.parent)) {
      const list = byParent.get(r.parent) ?? [];
      list.push(r);
      byParent.set(r.parent, list);
    } else {
      top.push(r);
    }
  }
  const out: LayerNode[] = [];
  const visit = (list: LayerNode[]) => {
    for (let i = list.length - 1; i >= 0; i--) {
      const n = list[i];
      out.push(n);
      const kids = byParent.get(n.id);
      if (kids && !collapsed.has(n.id)) visit(kids);
    }
  };
  visit(top);
  return out;
}

/** Pointer position within a row (0 = top edge, 1 = bottom edge) to a drop position. */
export function dropPosition(ratio: number, isContainer: boolean): DropPosition {
  if (isContainer) {
    if (ratio < 0.25) return "above";
    if (ratio > 0.75) return "below";
    return "inside";
  }
  return ratio < 0.5 ? "above" : "below";
}

/**
 * Resolves a drop to a parent and sibling index, or null when the drop is invalid
 * (onto itself, into its own subtree, or inside a non-container).
 */
export function resolveDrop(
  rows: LayerNode[],
  dragId: string,
  targetId: string,
  position: DropPosition,
): DropTarget | null {
  const byId = new Map(rows.map((r) => [r.id, r]));
  const target = byId.get(targetId);
  if (!byId.has(dragId) || !target || dragId === targetId) return null;
  for (let cur: LayerNode | undefined = target; cur; cur = byId.get(cur.parent)) {
    if (cur.id === dragId) return null;
  }
  const siblingsOf = (parent: string) =>
    rows.filter((r) => r.parent === parent && r.id !== dragId).sort((a, b) => a.index - b.index);
  if (position === "inside") {
    if (!target.is_container) return null;
    return { newParent: target.id, index: siblingsOf(target.id).length };
  }
  const siblings = siblingsOf(target.parent);
  const at = siblings.findIndex((s) => s.id === targetId);
  // Display is reversed: "above" in the panel means later in scene order (painted on top).
  return { newParent: target.parent, index: position === "above" ? at + 1 : at };
}
