import { clsx, type ClassValue } from "clsx";
import { twMerge } from "tailwind-merge";
import type { TaskStatus, WorkerKind } from "@/types/chaobot";

export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs));
}

export function formatRelativeTime(iso: string): string {
  const ts = new Date(iso).getTime();
  if (Number.isNaN(ts)) return "";
  const diffSec = Math.max(0, Math.floor((Date.now() - ts) / 1000));
  if (diffSec < 45) return "刚刚";
  if (diffSec < 3600) return `${Math.floor(diffSec / 60)} 分钟前`;
  if (diffSec < 86400) return `${Math.floor(diffSec / 3600)} 小时前`;
  const d = new Date(ts);
  return `${d.getMonth() + 1}/${d.getDate()} ${String(d.getHours()).padStart(2, "0")}:${String(
    d.getMinutes()
  ).padStart(2, "0")}`;
}

export function formatClockTime(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "--:--";
  return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
}

export const WORKER_META: Record<
  WorkerKind,
  {
    name: string;
    short: string;
    color: string;
    bg: string;
    description: string;
  }
> = {
  dsh: {
    name: "DSH 桌面端",
    short: "DS",
    color: "var(--bot-dsh)",
    bg: "var(--bot-dsh-bg)",
    description: "DeepSeek Harness Desktop 桥接协同与工程执行",
  },
};

export function getWorkerMeta(_worker?: string) {
  return WORKER_META.dsh;
}

/**
 * Defensive frontend splitter for any legacy persisted assistant messages that still contain
 * inline `<think>...</think>`, `<thinking>...</thinking>`, or `<thought>...</thought>` tags.
 */
export function splitThinkingContent(
  rawContent: string,
  explicitThinking?: string
): { content: string; thinking?: string } {
  const thinkingParts: string[] = [];
  if (explicitThinking?.trim()) {
    thinkingParts.push(explicitThinking.trim());
  }

  let remaining = rawContent ?? "";
  const tagPattern = /<(?:think|thinking|thought|\|thought\||\|think\|)>([\s\S]*?)<\/(?:think|thinking|thought|\|thought\||\|think\|)>/gi;
  remaining = remaining.replace(tagPattern, (_match, inner: string) => {
    const cleaned = inner.trim();
    if (cleaned) thinkingParts.push(cleaned);
    return "";
  });

  // Handle unclosed trailing <think> tag if model truncated mid-thought
  const unclosedPattern = /<(?:think|thinking|thought|\|thought\||\|think\|)>([\s\S]*)$/i;
  remaining = remaining.replace(unclosedPattern, (_match, inner: string) => {
    const cleaned = inner.trim();
    if (cleaned) thinkingParts.push(cleaned);
    return "";
  });

  // Strip stray closing tags
  remaining = remaining.replace(/<\/(?:think|thinking|thought|\|thought\||\|think\|)>/gi, "");

  return {
    content: remaining.trim(),
    thinking: thinkingParts.length > 0 ? thinkingParts.join("\n\n") : undefined,
  };
}

export const TASK_STATUS_META: Record<
  TaskStatus,
  {
    label: string;
    tone: "emerald" | "amber" | "coral" | "muted" | "accent";
  }
> = {
  queued: { label: "排队中", tone: "accent" },
  running: { label: "执行中", tone: "emerald" },
  waiting_input: { label: "等你回答", tone: "amber" },
  waiting_approval: { label: "待审批", tone: "amber" },
  paused: { label: "已暂停", tone: "muted" },
  completed: { label: "已完成", tone: "emerald" },
  failed: { label: "异常中断", tone: "coral" },
  cancelled: { label: "已取消", tone: "muted" },
};
