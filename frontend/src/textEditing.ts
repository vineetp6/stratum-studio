import { commands } from "./bindings";
import { safe } from "./safe";
import { useViewStore } from "./viewStore";

/**
 * Opens the text editor overlay on node `id`. Does nothing if the node is not a text node.
 * `created` marks a node the Text tool just made, so an empty result still reaches Rust and
 * deletes it.
 */
export async function openTextEditor(id: string, created = false): Promise<boolean> {
  const info = await safe(commands.getTextEditInfo(id));
  if (!info) return false;
  // Rust hides the node from the renderer while the overlay shows its text.
  await safe(commands.setEditingText(id));
  useViewStore.getState().setEditingText({ ...info, created });
  return true;
}

/**
 * Closes the editor and commits `text` in one `set_props` call (one undo entry). An empty
 * string makes Rust delete the node. An unchanged, non-empty string records nothing.
 */
export async function commitTextEditor(text: string): Promise<void> {
  const editing = useViewStore.getState().editingText;
  if (!editing) return;
  useViewStore.getState().setEditingText(null);
  if (text !== editing.string || text === "") {
    await safe(commands.setProps([{ node_id: editing.id, json: JSON.stringify({ text }) }]));
  }
  await safe(commands.setEditingText(null));
}
