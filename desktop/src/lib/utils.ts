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
  claude: {
    name: "Claude Code",
    short: "CC",
    color: "var(--bot-claude)",
    bg: "var(--bot-claude-bg)",
    description: "深度重构、架构分析与复杂单测",
  },
  codex: {
    name: "Codex",
    short: "CX",
    color: "var(--bot-codex)",
    bg: "var(--bot-codex-bg)",
    description: "快速 Bug 排查、补丁修复与 CLI 执行",
  },
  dsh: {
    name: "DSH",
    short: "DS",
    color: "var(--bot-dsh)",
    bg: "var(--bot-dsh-bg)",
    description: "DeepSeek Harness 日志洞察与工程分析",
  },
};

export const TASK_STATUS_META: Record<
  TaskStatus,
  {
    label: string;
    tone: "emerald" | "amber" | "coral" | "muted" | "accent";
  }
> = {
  queued: { label: "排队中", tone: "accent" },
  running: { label: "执行中", tone: "emerald" },
  waiting_approval: { label: "待审批", tone: "amber" },
  paused: { label: "已暂停", tone: "muted" },
  completed: { label: "已完成", tone: "emerald" },
  failed: { label: "异常中断", tone: "coral" },
  cancelled: { label: "已取消", tone: "muted" },
};
