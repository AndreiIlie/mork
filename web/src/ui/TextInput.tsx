import { type ChangeEventHandler, useEffect, useLayoutEffect, useRef } from "react";

function fitHeight(el: HTMLTextAreaElement, maxHeight?: number) {
  // Hide scrollbars while measuring so their width cannot rewrap lines, and add border height for border-box.
  el.style.overflowY = "hidden";
  el.style.height = "auto";
  const height = el.scrollHeight + (el.offsetHeight - el.clientHeight);
  el.style.height = `${maxHeight === undefined ? height : Math.min(maxHeight, height)}px`;
  el.style.overflowY = "";
}

export function useAutoHeight(value: string, maxHeight?: number) {
  const box = useRef<HTMLTextAreaElement>(null);
  useLayoutEffect(() => {
    if (box.current !== null) fitHeight(box.current, maxHeight);
  }, [value, maxHeight]);
  useEffect(() => {
    const el = box.current;
    if (el === null) return;
    let width = -1;
    // Refit only on unrounded width changes so wrapped lines adjust without overriding manual vertical resize.
    const watch = new ResizeObserver(([entry]) => {
      if (entry === undefined || entry.contentRect.width === width) return;
      width = entry.contentRect.width;
      fitHeight(el, maxHeight);
    });
    watch.observe(el);
    return () => watch.disconnect();
  }, [maxHeight]);
  return box;
}

interface TextInputProps {
  id?: string;
  label?: string;
  width?: "sm" | "md" | "fill";
  autoFocus?: boolean;
  value: string;
  onChange: ChangeEventHandler<HTMLInputElement>;
  placeholder?: string;
}

export function TextInput({ id, label, width, autoFocus, value, onChange, placeholder }: TextInputProps) {
  return (
    <input
      id={id}
      aria-label={label}
      autoFocus={autoFocus}
      value={value}
      onChange={onChange}
      placeholder={placeholder}
      className={`h-[30px] min-w-0 border border-gray-400 bg-background-100 px-3 text-label-13 text-gray-1000 placeholder:text-gray-700 disabled:cursor-not-allowed disabled:opacity-50 ${width ? "font-mono tabular-nums" : ""} ${width === "sm" ? "w-[88px]" : width === "md" ? "w-[128px]" : width === "fill" ? "flex-1" : "w-full"}`}
    />
  );
}

interface TextAreaProps {
  id?: string;
  label?: string;
  width?: "fill";
  value: string;
  onChange: ChangeEventHandler<HTMLTextAreaElement>;
  placeholder?: string;
}

export function TextArea({ id, label, width, value, onChange, placeholder }: TextAreaProps) {
  const box = useAutoHeight(value, 208);
  return (
    <textarea
      ref={box}
      id={id}
      aria-label={label}
      rows={1}
      spellCheck={false}
      value={value}
      onChange={onChange}
      placeholder={placeholder}
      className={`block min-h-[30px] min-w-0 resize-y overflow-y-auto border border-gray-400 bg-background-100 px-3 py-[6px] font-mono text-label-13 text-gray-1000 placeholder:text-gray-700 disabled:cursor-not-allowed disabled:opacity-50 ${width === "fill" ? "flex-1" : "w-full"}`}
    />
  );
}
