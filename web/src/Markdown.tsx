import { memo, useEffect, useRef, useState, type ReactNode } from "react";
import { gfmTableFromMarkdown } from "mdast-util-gfm-table";
import { gfmTable } from "micromark-extension-gfm-table";
import ReactMarkdown, { type Components } from "react-markdown";

interface MdNode {
  type: string;
  value?: string;
  url?: string;
  children?: MdNode[];
}

const SKIP_NODES = new Set(["link", "linkReference", "definition", "code", "inlineCode", "html"]);
const URL_RE = /https?:\/\/[^\s<>]+/g;
const TRAILING_PUNCT = /[.,;:!?'"”’]$/;
const CLOSE_BRACKET: Record<string, string> = { ")": "(", "]": "[", "}": "{" };

function trimUrl(raw: string): string {
  let end = raw.length;
  while (end > 0) {
    const ch = raw[end - 1];
    if (TRAILING_PUNCT.test(ch)) {
      end -= 1;
      continue;
    }
    const open = CLOSE_BRACKET[ch];
    if (open !== undefined) {
      const slice = raw.slice(0, end);
      if (slice.split(ch).length > slice.split(open).length) {
        end -= 1;
        continue;
      }
    }
    break;
  }
  return raw.slice(0, end);
}

function linkText(value: string): MdNode[] | null {
  URL_RE.lastIndex = 0;
  const out: MdNode[] = [];
  let cursor = 0;
  let changed = false;
  let match: RegExpExecArray | null;
  while ((match = URL_RE.exec(value)) !== null) {
    const start = match.index;
    if (start > 0 && /[A-Za-z0-9_]/.test(value[start - 1])) continue;
    const url = trimUrl(match[0]);
    if (url === "http://" || url === "https://") continue;
    if (start > cursor) out.push({ type: "text", value: value.slice(cursor, start) });
    out.push({ type: "link", url, children: [{ type: "text", value: url }] });
    cursor = start + url.length;
    changed = true;
  }
  if (!changed) return null;
  if (cursor < value.length) out.push({ type: "text", value: value.slice(cursor) });
  return out;
}

function walkLinks(node: MdNode): void {
  if (SKIP_NODES.has(node.type) || !Array.isArray(node.children)) return;
  const next: MdNode[] = [];
  let replaced = false;
  for (const child of node.children) {
    if (child.type === "text" && typeof child.value === "string") {
      const parts = linkText(child.value);
      if (parts !== null) {
        next.push(...parts);
        replaced = true;
        continue;
      }
    } else {
      walkLinks(child);
    }
    next.push(child);
  }
  if (replaced) node.children = next;
}

// Remark step: parses GFM pipe tables without enabling remark-gfm's other syntax extensions.
function remarkGfmTable(this: { data(): object }) {
  const data = this.data() as { micromarkExtensions?: unknown[]; fromMarkdownExtensions?: unknown[] };
  (data.micromarkExtensions ??= []).push(gfmTable());
  (data.fromMarkdownExtensions ??= []).push(gfmTableFromMarkdown());
}

// Remark step: links bare http(s) URLs in prose without adding a markdown dependency or matching other schemes.
function autolinkBareUrls() {
  return (tree: unknown) => {
    if (typeof tree === "object" && tree !== null && "type" in tree) {
      walkLinks(tree as MdNode);
    }
  };
}

const REMARK_PLUGINS = [remarkGfmTable, autolinkBareUrls];

// Styled strictly with web/DESIGN.md tokens; raw HTML is escaped and images stay plain text (no <img> fetches).
const BASE_COMPONENTS: Components = {
  p: ({ children }) => <p className="mb-2 last:mb-0">{children}</p>,
  strong: ({ children }) => <strong className="font-semibold text-gray-1000">{children}</strong>,
  a: ({ href, children }) => (
    <a
      href={href}
      target="_blank"
      rel="noreferrer"
      className="text-gray-1000 underline decoration-gray-500 underline-offset-2 hover:decoration-gray-1000"
    >
      {children}
    </a>
  ),
  img: ({ alt }) => <span className="text-label-12 text-gray-700">{alt ? `[image: ${alt}]` : "[image]"}</span>,
  ul: ({ children }) => <ul className="mb-2 list-disc space-y-1 pl-5 last:mb-0">{children}</ul>,
  ol: ({ start, children }) => (
    <ol start={start} className="mb-2 list-decimal space-y-1 pl-5 last:mb-0">
      {children}
    </ol>
  ),
  blockquote: ({ children }) => (
    <blockquote className="mb-2 border-l border-gray-400 pl-3 text-gray-900 last:mb-0">{children}</blockquote>
  ),
  h1: ({ children }) => <p className="mb-1.5 font-semibold text-gray-1000 last:mb-0">{children}</p>,
  h2: ({ children }) => <p className="mb-1.5 font-semibold text-gray-1000 last:mb-0">{children}</p>,
  h3: ({ children }) => <p className="mb-1.5 font-semibold text-gray-1000 last:mb-0">{children}</p>,
  h4: ({ children }) => <p className="mb-1.5 font-semibold text-gray-1000 last:mb-0">{children}</p>,
  hr: () => <hr className="my-3 border-gray-400" />,
};

const COPIED_MS = 1800;

function CodeBlock({ codeBg, hoverBg, children }: { codeBg: string; hoverBg: string; children?: ReactNode }) {
  const preRef = useRef<HTMLPreElement>(null);
  const timerRef = useRef<number | null>(null);
  const mountedRef = useRef(true);
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    };
  }, []);

  const copy = () => {
    const text = (preRef.current?.textContent ?? "").replace(/\n$/, "");
    if (!navigator.clipboard?.writeText) return;
    try {
      void Promise.resolve(navigator.clipboard.writeText(text))
        .then(() => {
          if (!mountedRef.current) return;
          setCopied(true);
          if (timerRef.current !== null) window.clearTimeout(timerRef.current);
          timerRef.current = window.setTimeout(() => {
            timerRef.current = null;
            setCopied(false);
          }, COPIED_MS);
        })
        .catch(() => {});
    } catch {
      // Ignore synchronous clipboard denials so the label stays Copy.
    }
  };

  return (
    <div className="relative mb-2 last:mb-0">
      <pre
        ref={preRef}
        className={`overflow-x-auto border border-gray-400 ${codeBg} p-3 pr-20 font-mono text-label-13 text-gray-1000`}
      >
        {children}
      </pre>
      <div className={`absolute top-px right-px ${codeBg} pt-2 pr-2 pl-2`}>
        <button
          type="button"
          onClick={copy}
          aria-label={copied ? "Copied" : "Copy code"}
          className={`block h-6 cursor-pointer border px-2 font-sans text-label-12 transition-colors ${codeBg} ${hoverBg} ${
            copied
              ? "border-gray-500 text-gray-1000"
              : "border-gray-400 text-gray-700 hover:border-gray-500 hover:text-gray-1000 focus-visible:border-gray-500 focus-visible:text-gray-1000"
          }`}
        >
          {copied ? "Copied" : "Copy"}
        </button>
      </div>
    </div>
  );
}

function tableAlign(align?: string): string {
  if (align === "right") return "text-right";
  if (align === "center") return "text-center";
  return "text-left";
}

function makeComponents(codeBg: string, hoverBg: string): Components {
  return {
    ...BASE_COMPONENTS,
    pre: ({ children }) => (
      <CodeBlock codeBg={codeBg} hoverBg={hoverBg}>
        {children}
      </CodeBlock>
    ),
    code: ({ children }) => (
      <code
        className={`${codeBg} px-1 font-mono text-label-13 text-gray-1000 [pre_&]:bg-transparent [pre_&]:p-0 [thead_&]:bg-transparent [thead_&]:px-0`}
      >
        {children}
      </code>
    ),
    table: ({ children }) => (
      <div className="mb-2 overflow-x-auto border border-gray-400 last:mb-0">
        <table className="w-full border-collapse text-left text-copy-13">{children}</table>
      </div>
    ),
    thead: ({ children }) => <thead className={codeBg}>{children}</thead>,
    tbody: ({ children }) => <tbody className="divide-y divide-gray-400 border-t border-gray-400">{children}</tbody>,
    tr: ({ children }) => <tr>{children}</tr>,
    th: ({ style, children }) => (
      <th
        scope="col"
        className={`whitespace-nowrap px-3 py-2 text-label-13 font-medium text-gray-900 ${tableAlign(style?.textAlign)}`}
      >
        {children}
      </th>
    ),
    td: ({ style, children }) => (
      <td className={`px-3 py-2 align-top text-copy-13 ${tableAlign(style?.textAlign)}`}>{children}</td>
    ),
  };
}

const COMPONENTS = makeComponents("bg-gray-100", "hover:bg-gray-200");
const ELEVATED_COMPONENTS = makeComponents("bg-background-100", "hover:bg-gray-100");

export const Markdown = memo(function Markdown({
  text,
  className = "text-gray-1000",
  elevated = false,
}: {
  text: string;
  className?: string;
  elevated?: boolean;
}) {
  return (
    <div className={`max-w-[74ch] break-words text-copy-14 ${className}`}>
      <ReactMarkdown remarkPlugins={REMARK_PLUGINS} components={elevated ? ELEVATED_COMPONENTS : COMPONENTS}>
        {text}
      </ReactMarkdown>
    </div>
  );
});
