import { useEffect, useLayoutEffect, useRef } from "react";
import { events } from "./bindings";
import { commitTextEditor } from "./textEditing";
import { useViewStore } from "./viewStore";

/**
 * Textarea laid over the text node being edited. It matches the node's position, font
 * size (scaled by zoom), colour and alignment. Enter inserts a newline; blur, Escape and
 * Ctrl+Enter commit.
 */
export function TextEditor() {
  const editing = useViewStore((s) => s.editingText);
  const viewport = useViewStore((s) => s.viewport);
  const ref = useRef<HTMLTextAreaElement>(null);
  const id = editing?.id;

  // Focus once per editing session, with the caret at the end.
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.focus();
    el.setSelectionRange(el.value.length, el.value.length);
    const t = setTimeout(() => {
      if (document.activeElement !== el) el.focus();
    }, 0);
    return () => clearTimeout(t);
  }, [id]);

  // Edit > Undo and Redo go to the textarea while it is open (the native accelerator
  // would otherwise undo the document).
  useEffect(() => {
    if (!id) return;
    let off: (() => void) | undefined;
    let cancelled = false;
    events.menuAction
      .listen((e) => {
        const el = ref.current;
        if (!el || typeof document.execCommand !== "function") return;
        if (e.payload.action === "text-undo") {
          el.focus();
          document.execCommand("undo");
        } else if (e.payload.action === "text-redo") {
          el.focus();
          document.execCommand("redo");
        }
      })
      .then((u) => (cancelled ? u() : (off = u)))
      .catch(() => {});
    return () => {
      cancelled = true;
      off?.();
    };
  }, [id]);

  // Grow with the content: auto-width text widens, fixed-width text keeps its width.
  const zoom = viewport.zoom;
  const fit = () => {
    const el = ref.current;
    if (!el || !editing) return;
    el.style.height = "0px";
    el.style.height = `${el.scrollHeight}px`;
    if (editing.auto_width) {
      el.style.width = "0px";
      el.style.width = `${Math.max(el.scrollWidth + 2, editing.size * zoom * 0.5)}px`;
    }
  };
  useLayoutEffect(fit);

  if (!editing) return null;  const commit = () => void commitTextEditor(ref.current?.value ?? "");

  return (
    <textarea
      ref={ref}
      data-testid="text-editor"
      aria-label="Edit text"
      key={editing.id}
      defaultValue={editing.string}
      spellCheck={false}
      wrap={editing.auto_width ? "off" : "soft"}
      className="absolute m-0 resize-none overflow-hidden border-0 bg-transparent p-0 outline outline-1 outline-blue-500"
      style={{
        left: editing.x * zoom + viewport.pan_x,
        top: editing.y * zoom + viewport.pan_y,
        width: editing.auto_width ? undefined : editing.w * zoom,
        fontFamily: `"${editing.family}", sans-serif`,
        fontSize: editing.size * zoom,
        fontWeight: editing.weight,
        lineHeight: editing.line_height,
        letterSpacing: editing.letter_spacing * zoom,
        textAlign: editing.align as "left" | "center" | "right",
        color: editing.color,
        caretColor: editing.color,
        whiteSpace: editing.auto_width ? "pre" : "pre-wrap",
        overflowWrap: editing.auto_width ? "normal" : "break-word",
      }}
      onInput={fit}
      onBlur={commit}
      onKeyDown={(e) => {
        e.stopPropagation();
        if (e.key === "Escape" || (e.key === "Enter" && (e.ctrlKey || e.metaKey))) {
          e.preventDefault();
          commit();
        }
      }}
      // The canvas host would start a gesture or a new text box.
      onPointerDown={(e) => e.stopPropagation()}
      onPointerUp={(e) => e.stopPropagation()}
      onDoubleClick={(e) => e.stopPropagation()}
    />
  );
}
