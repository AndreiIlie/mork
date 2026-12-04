import { useLayoutEffect, useRef, type ReactNode } from "react";

/** A modal laid over the Card Room (its nearest `main`), closed by Escape or the `close` its children are given; the caller restores focus in `onClose`. */
export function RoomDialog({ label, onClose, onResize, children }: {
  label: string;
  onClose: () => void;
  onResize?: () => void;
  children: (close: () => void) => ReactNode;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const resized = useRef(onResize);
  resized.current = onResize;

  useLayoutEffect(() => {
    const modal = dialog.current;
    if (modal === null) return;
    const room = modal.closest("main") ?? document.documentElement;
    const place = () => {
      const rect = room.getBoundingClientRect();
      Object.assign(modal.style, {
        left: `${rect.left}px`, top: `${rect.top}px`, width: `${rect.width}px`, height: `${rect.height}px`,
      });
      resized.current?.();
    };
    modal.showModal();
    place();
    const observer = new ResizeObserver(place);
    observer.observe(room);
    return () => {
      observer.disconnect();
      if (modal.open) modal.close();
    };
  }, []);

  function close() {
    const modal = dialog.current;
    if (!modal?.open) return;
    modal.close();
    onClose();
  }

  return (
    <dialog ref={dialog} aria-label={label} onCancel={(event) => { event.preventDefault(); close(); }}
      onKeyDown={(event) => {
        if (event.key !== "Escape" || event.nativeEvent.isComposing) return;
        event.preventDefault();
        event.stopPropagation();
        close();
      }}
      className="fixed inset-auto m-0 max-h-none max-w-none border-0 bg-background-100 p-0 text-gray-1000 backdrop:bg-background-100/65">
      {children(close)}
    </dialog>
  );
}
