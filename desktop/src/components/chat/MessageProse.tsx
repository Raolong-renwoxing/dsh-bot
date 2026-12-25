import type { ReactNode } from "react";

interface MessageProseProps {
  content: string;
  streaming?: boolean;
}

function renderInline(line: string): ReactNode[] {
  const tokens = line.split(/(\*\*[^*]+\*\*|`[^`]+`)/g);
  return tokens.map((tok, i) => {
    if (tok.startsWith("**") && tok.endsWith("**")) {
      return (
        <strong key={i} className="font-semibold text-[var(--on-surface)]">
          {tok.slice(2, -2)}
        </strong>
      );
    }
    if (tok.startsWith("`") && tok.endsWith("`")) {
      return (
        <code
          key={i}
          className="mx-0.5 rounded-[6px] border border-[var(--hairline)] bg-[var(--surface-high)] px-1.5 py-[1px] font-mono text-[12.5px] text-[var(--on-surface)]"
        >
          {tok.slice(1, -1)}
        </code>
      );
    }
    return <span key={i}>{tok}</span>;
  });
}

export function MessageProse({ content, streaming }: MessageProseProps) {
  if (!content && streaming) {
    return (
      <span className="inline-flex items-center gap-1.5 text-[var(--on-surface-variant)]">
        正在整理回复
        <span className="animate-cursor-breathe inline-block h-4 w-[2px] rounded-full bg-[var(--accent)]" />
      </span>
    );
  }

  const blocks = content.split(/\n{2,}/);

  return (
    <div className="space-y-2.5 text-[14.5px] leading-[1.6] text-[var(--on-surface)]/92">
      {blocks.map((block, idx) => {
        const lines = block.split("\n");
        const isLastBlock = idx === blocks.length - 1;
        const isList = lines.every((l) => /^\s*([-*]|\d+\.)\s+/.test(l));

        if (isList) {
          return (
            <ul key={idx} className="space-y-1.5 pl-1">
              {lines.map((line, li) => {
                const cleaned = line.replace(/^\s*([-*]|\d+\.)\s+/, "");
                const isLastLine = isLastBlock && li === lines.length - 1;
                return (
                  <li key={li} className="flex items-start gap-2">
                    <span className="mt-[9px] h-1.5 w-1.5 shrink-0 rounded-full bg-[var(--accent)]/70" />
                    <span className="min-w-0 flex-1">
                      {renderInline(cleaned)}
                      {streaming && isLastLine && (
                        <span className="animate-cursor-breathe ml-1 inline-block h-[14px] w-[2px] translate-y-[2px] rounded-full bg-[var(--accent)]" />
                      )}
                    </span>
                  </li>
                );
              })}
            </ul>
          );
        }

        return (
          <p key={idx} className="whitespace-pre-wrap">
            {lines.map((line, li) => (
              <span key={li}>
                {renderInline(line)}
                {li < lines.length - 1 && <br />}
              </span>
            ))}
            {streaming && isLastBlock && (
              <span className="animate-cursor-breathe ml-1 inline-block h-[14px] w-[2px] translate-y-[2px] rounded-full bg-[var(--accent)]" />
            )}
          </p>
        );
      })}
    </div>
  );
}
