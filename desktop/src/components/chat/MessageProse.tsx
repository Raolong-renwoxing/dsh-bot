import { memo, isValidElement, useState, type ReactNode } from "react";
import { Check, Copy } from "lucide-react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";

interface MessageProseProps {
  content: string;
  streaming?: boolean;
}

function CodeBlock({ language, code }: { language: string; code: string }) {
  const [copied, setCopied] = useState(false);

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(code);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1800);
    } catch {
      // Ignore clipboard permission errors
    }
  };

  return (
    <div className="my-3 overflow-hidden rounded-[var(--r-md)] border border-[var(--hairline)] bg-[var(--surface-code)]">
      <div className="flex items-center justify-between border-b border-[var(--hairline)] px-3.5 py-1.5 text-[length:var(--fs-2xs)] text-[var(--on-surface-muted)]">
        <span className="font-mono uppercase tracking-[0.04em]">{language || "code"}</span>
        <button
          type="button"
          onClick={() => void handleCopy()}
          className="inline-flex min-h-6 items-center gap-1 rounded-[var(--r-xs)] px-1.5 py-0.5 text-[length:var(--fs-2xs)] text-[var(--on-surface-variant)] transition-colors hover:bg-[var(--surface-high)] hover:text-[var(--on-surface)]"
        >
          {copied ? (
            <>
              <Check className="h-3 w-3 text-[var(--emerald)]" />
              <span className="text-[var(--emerald)]">已复制</span>
            </>
          ) : (
            <>
              <Copy className="h-3 w-3" />
              <span>复制</span>
            </>
          )}
        </button>
      </div>
      <pre className="m-0 overflow-x-auto px-3.5 py-3 font-mono text-[0.86em] leading-[1.65] text-[var(--on-surface)]/92">
        <code>{code}</code>
      </pre>
    </div>
  );
}

export const MessageProse = memo(function MessageProse({ content, streaming }: MessageProseProps) {
  if (!content && streaming) {
    return (
      <span className="inline-flex items-center gap-1.5 text-[var(--on-surface-variant)]">
        正在整理回复
        <span className="animate-cursor-breathe inline-block h-4 w-[2px] rounded-full bg-[var(--accent)]" />
      </span>
    );
  }

  return (
    <div className="chaobot-markdown text-[length:var(--fs-base)] leading-[1.64] text-[var(--on-surface)]/92 break-words">
      <ReactMarkdown
        remarkPlugins={[remarkGfm]}
        components={{
          h1: ({ children }) => (
            <h1 className="mt-4 mb-2 text-[1.28em] font-semibold tracking-[-0.015em] text-[var(--on-surface)] first:mt-0">
              {children}
            </h1>
          ),
          h2: ({ children }) => (
            <h2 className="mt-4 mb-2 text-[1.14em] font-semibold tracking-[-0.01em] text-[var(--on-surface)] first:mt-0">
              {children}
            </h2>
          ),
          h3: ({ children }) => (
            <h3 className="mt-3.5 mb-1.5 text-[1.04em] font-semibold text-[var(--on-surface)] first:mt-0">
              {children}
            </h3>
          ),
          h4: ({ children }) => (
            <h4 className="mt-3 mb-1 text-[0.96em] font-semibold text-[var(--on-surface)]/90 first:mt-0">
              {children}
            </h4>
          ),
          p: ({ children }) => <p className="my-2 first:mt-0 last:mb-0">{children}</p>,
          strong: ({ children }) => (
            <strong className="font-semibold text-[var(--on-surface)]">{children}</strong>
          ),
          em: ({ children }) => <em className="italic text-[var(--on-surface)]/90">{children}</em>,
          del: ({ children }) => (
            <del className="text-[var(--on-surface-muted)] line-through">{children}</del>
          ),
          hr: () => <hr className="my-4 border-t border-[var(--hairline)]" />,
          blockquote: ({ children }) => (
            <blockquote className="my-3 rounded-r-[var(--r-sm)] border-l-[3px] border-[var(--accent)] bg-[var(--surface-card)] py-2 pr-3.5 pl-3.5 text-[0.93em] text-[var(--on-surface-variant)]">
              {children}
            </blockquote>
          ),
          a: ({ href, children }) => (
            <a
              href={href}
              target="_blank"
              rel="noopener noreferrer"
              className="text-[var(--accent)] underline decoration-dotted underline-offset-4 transition-opacity hover:opacity-80"
            >
              {children}
            </a>
          ),
          ul: ({ children }) => (
            <ul className="my-2 list-disc space-y-1.5 pl-5 marker:text-[var(--accent)] first:mt-0 last:mb-0">
              {children}
            </ul>
          ),
          ol: ({ children }) => (
            <ol className="tnum my-2 list-decimal space-y-1.5 pl-5 marker:font-mono marker:text-[0.9em] marker:text-[var(--on-surface-muted)] first:mt-0 last:mb-0">
              {children}
            </ol>
          ),
          li: ({ children }) => <li className="pl-0.5 leading-[1.6]">{children}</li>,
          table: ({ children }) => (
            <div
              tabIndex={0}
              role="region"
              aria-label="数据表格"
              className="my-3 overflow-x-auto rounded-[var(--r-md)] border border-[var(--hairline)] bg-[var(--surface-card)]"
            >
              <table className="w-full border-collapse text-left text-[0.9em] leading-[1.5]">
                {children}
              </table>
            </div>
          ),
          thead: ({ children }) => (
            <thead className="border-b border-[var(--hairline)] bg-[var(--surface-dim)] text-[0.92em] font-medium text-[var(--on-surface)]">
              {children}
            </thead>
          ),
          tbody: ({ children }) => (
            <tbody className="divide-y divide-[var(--hairline)]">{children}</tbody>
          ),
          th: ({ children }) => <th className="px-3.5 py-2 font-medium">{children}</th>,
          td: ({ children }) => (
            <td className="px-3.5 py-2 align-top text-[var(--on-surface-variant)]">{children}</td>
          ),
          pre: ({ children }) => {
            const codeChild = isValidElement<{ className?: string; children?: ReactNode }>(children)
              ? children
              : null;
            const cls = codeChild?.props?.className ?? "";
            const match = /language-([\w+-]+)/.exec(cls);
            const rawText = extractText(codeChild ? codeChild.props.children : children).replace(/\n$/, "");
            return <CodeBlock language={match?.[1] ?? ""} code={rawText} />;
          },
          code: ({ children, ...rest }) => (
            <code
              {...rest}
              className="mx-0.5 rounded-[var(--r-xs)] border border-[var(--hairline)] bg-[var(--surface-dim)] px-1.5 py-[1px] font-mono text-[0.86em] text-[var(--on-surface)]"
            >
              {children}
            </code>
          ),
          input: ({ type, checked }) => {
            if (type === "checkbox") {
              return (
                <input
                  type="checkbox"
                  checked={Boolean(checked)}
                  readOnly
                  className="mr-1.5 h-3.5 w-3.5 translate-y-[1.5px] rounded accent-[var(--accent)]"
                />
              );
            }
            return null;
          },
        }}
      >
        {content}
      </ReactMarkdown>
      {streaming && (
        <span className="animate-cursor-breathe ml-1 inline-block h-[1em] w-[2px] translate-y-[2px] rounded-full bg-[var(--accent)]" />
      )}
    </div>
  );
});

function extractText(node: ReactNode): string {
  if (typeof node === "string" || typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(extractText).join("");
  return "";
}
