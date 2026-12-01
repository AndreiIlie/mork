import { useId, useLayoutEffect, useRef, useState } from "react";
import { countdown } from "./format";
import { Button } from "./ui/Button";

function localInput(ms: number) {
  const local = new Date(ms);
  return new Date(ms - local.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
}

export function EarlyReset({ name, deadline, disabled, save, nowMs }: {
  name: string;
  deadline?: number;
  disabled: boolean;
  save: (at: number | null) => void;
  nowMs: number;
}) {
  const end = deadline != null && deadline > nowMs ? deadline : undefined;
  const [open, setOpen] = useState(false);
  const id = useId();
  const root = useRef<HTMLDivElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const [value, setValue] = useState("");
  const parsed = new Date(value).getTime();

  const close = () => {
    setOpen(false);
    root.current?.querySelector("button")?.focus({ preventScroll: true });
  };

  useLayoutEffect(() => {
    const trigger = root.current?.querySelector("button");
    const popup = panel.current;
    if (!open || !trigger || !popup) return;
    const position = () => {
      const anchor = trigger.getBoundingClientRect();
      const bounds = popup.getBoundingClientRect();
      const below = anchor.bottom + 4;
      const above = anchor.top - 4 - bounds.height;
      popup.style.top = (below + bounds.height > window.innerHeight - 8 && above >= 8 ? above : below) + "px";
      popup.style.left = Math.max(8, Math.min(window.innerWidth - bounds.width - 8, anchor.right - bounds.width)) + "px";
    };
    position();
    popup.querySelector("input")?.focus({ preventScroll: true });
    const outside = (e: PointerEvent) => {
      if (!root.current?.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener("pointerdown", outside);
    window.addEventListener("scroll", position, true);
    window.addEventListener("resize", position);
    return () => {
      document.removeEventListener("pointerdown", outside);
      window.removeEventListener("scroll", position, true);
      window.removeEventListener("resize", position);
    };
  }, [open]);

  const commit = (next: number | null) => {
    save(next);
    close();
  };

  const toggle = () => {
    if (open) {
      close();
    } else {
      setValue(end === undefined ? "" : localInput(end));
      setOpen(true);
    }
  };

  return (
    <div
      ref={root}
      onKeyDown={(event) => {
        if (open && event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          close();
        }
      }}
      onBlur={(event) => {
        if (open && event.relatedTarget && !event.currentTarget.contains(event.relatedTarget)) setOpen(false);
      }}
    >
      <Button
        tier="secondary" size="sm" disabled={disabled}
        aria-label={`Edit early reset for ${name}`} aria-expanded={open} aria-haspopup="dialog"
        aria-controls={open ? id : undefined} pressed={open || undefined}
        title={end === undefined ? undefined : new Date(end).toLocaleString()}
        onClick={toggle}
      >
        {end === undefined ? "Early reset" : `Early reset in ${countdown(end - nowMs)}`}
      </Button>
      {open && (
        <div
          ref={panel} id={id} role="dialog" aria-label={`Early reset for ${name}`}
          className="fixed z-20 w-[244px] max-w-[calc(100vw-16px)] border border-gray-400 bg-background-200 p-3"
        >
          <form
            className="flex flex-col gap-3"
            onSubmit={(event) => {
              event.preventDefault();
              if (!disabled && parsed > nowMs) commit(parsed);
            }}
          >
            <label className="flex flex-col gap-2 text-label-12 text-gray-900">
              Reset at (local time)
              <input
                type="datetime-local" value={value} min={localInput(nowMs + 60_000)}
                onChange={(event) => setValue(event.target.value)}
                className="h-control min-w-0 w-full border border-gray-400 bg-background-100 px-2 font-mono text-label-12 tabular-nums text-gray-1000"
              />
            </label>
            <div className="flex items-center justify-end gap-2">
              {end !== undefined && (
                <span className="mr-auto">
                  <Button tier="ghost" size="sm" disabled={disabled} onClick={() => commit(null)}>Clear</Button>
                </span>
              )}
              <Button tier="secondary" size="sm" onClick={close}>Cancel</Button>
              <Button tier="primary" size="sm" type="submit" disabled={disabled || !(parsed > nowMs)}>Set</Button>
            </div>
          </form>
        </div>
      )}
    </div>
  );
}
