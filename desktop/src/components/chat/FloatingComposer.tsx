import { useEffect, useRef, useState } from "react";
import { ArrowUp, FolderOpen, GitBranch, Mic, Paperclip, Plus, X } from "lucide-react";
import { BotAvatar } from "@/components/ui/BotAvatar";
import { Switch } from "@/components/ui/Switch";
import { cn, WORKER_META } from "@/lib/utils";
import { useChaoBot } from "@/store/useChaoBotStore";
import type { WorkerKind } from "@/types/chaobot";

interface FloatingComposerProps {
  externalDispatchOpen: boolean;
  onExternalDispatchHandled: () => void;
}

export function FloatingComposer({
  externalDispatchOpen,
  onExternalDispatchHandled,
}: FloatingComposerProps) {
  const { activeSessionId, tasks, config, sendMessage, dispatchQuickTask } = useChaoBot();

  const [text, setText] = useState("");
  const [popoverOpen, setPopoverOpen] = useState(false);
  const [selectedWorker, setSelectedWorker] = useState<WorkerKind | null>(null);
  const [dispatchRepo, setDispatchRepo] = useState(config.tools.defaultRepoRoot);
  const [isolateWorktree, setIsolateWorktree] = useState(config.safety.isolateWorktreesByDefault);
  const [attachedFile, setAttachedFile] = useState<string | null>(null);
  const [voiceNotice, setVoiceNotice] = useState(false);

  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const activeTask =
    activeSessionId === "chaobot" ? undefined : tasks.find((t) => t.id === activeSessionId);

  useEffect(() => {
    setDispatchRepo(config.tools.defaultRepoRoot);
    setIsolateWorktree(config.safety.isolateWorktreesByDefault);
  }, [config.safety.isolateWorktreesByDefault, config.tools.defaultRepoRoot]);

  useEffect(() => {
    if (externalDispatchOpen) {
      setPopoverOpen(true);
      onExternalDispatchHandled();
    }
  }, [externalDispatchOpen, onExternalDispatchHandled]);

  // Auto-grow textarea cleanly without layout jitter
  useEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    if (!text) {
      el.style.height = "24px";
      return;
    }
    el.style.height = "24px";
    el.style.height = `${Math.min(el.scrollHeight, 136)}px`;
  }, [text]);

  const handleSubmit = async () => {
    const trimmed = text.trim();
    if (!trimmed) return;
    const payloadText = attachedFile ? `${trimmed}\n[附件: ${attachedFile}]` : trimmed;
    setText("");
    setAttachedFile(null);
    setPopoverOpen(false);

    if (activeSessionId === "chaobot" && selectedWorker) {
      const worker = selectedWorker;
      setSelectedWorker(null);
      await dispatchQuickTask({
        worker,
        prompt: payloadText,
        repoRoot: dispatchRepo || config.tools.defaultRepoRoot,
        isolateWorktree,
      });
      return;
    }

    await sendMessage(payloadText);
  };

  return (
    <div className="pointer-events-none fixed right-0 bottom-0 left-[276px] z-30 flex flex-col items-center px-5 pb-5 max-md:left-0">
      {/* Subtle bottom gradient veil so scrolling content melts softly under the pill */}
      <div
        aria-hidden="true"
        className="pointer-events-none fixed right-0 bottom-0 left-[276px] -z-10 h-28 max-md:left-0"
        style={{
          background:
            "linear-gradient(to top, rgba(var(--surface-veil-rgb), 0.96) 28%, rgba(var(--surface-veil-rgb), 0.55) 70%, transparent)",
        }}
      />

      <div className="pointer-events-auto relative w-full max-w-[740px]">
        {/* Quick Dispatch & Attachment Frosted Popover */}
        {popoverOpen && (
          <div className="glass-modal animate-modal-enter mb-2.5 rounded-[22px] p-4">
            <div className="mb-3 flex items-center justify-between">
              <span className="text-[13px] font-medium text-[var(--on-surface)]">快捷派单与附件</span>
              <button
                type="button"
                onClick={() => setPopoverOpen(false)}
                className="rounded-lg p-1 text-[var(--on-surface-muted)] hover:bg-[var(--surface-high)] hover:text-[var(--on-surface)]"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>

            <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
              {(["claude", "codex", "dsh"] as const).map((kind) => {
                const meta = WORKER_META[kind];
                const active = selectedWorker === kind;
                return (
                  <button
                    key={kind}
                    type="button"
                    onClick={() => {
                      setSelectedWorker(active ? null : kind);
                      textareaRef.current?.focus();
                    }}
                    className={cn(
                      "flex items-center gap-2.5 rounded-[14px] border p-2.5 text-left transition-all",
                      active
                        ? "border-white/25 bg-white/[0.1]"
                        : "border-[var(--hairline)] bg-[var(--surface-card)] hover:bg-[var(--surface-high)]"
                    )}
                  >
                    <BotAvatar kind={kind} size="sm" />
                    <div className="min-w-0">
                      <p className="text-[13px] font-medium text-[var(--on-surface)]">{meta.name}</p>
                      <p className="truncate text-[11px] text-[var(--on-surface-muted)]">{meta.description}</p>
                    </div>
                  </button>
                );
              })}
            </div>

            <div className="mt-3 flex flex-wrap items-center justify-between gap-3 border-t border-[var(--hairline)] pt-3 text-[12.5px]">
              <div className="flex min-w-0 flex-1 items-center gap-2 rounded-xl border border-[var(--hairline)] bg-[var(--surface-input)] px-2.5 py-1.5">
                <FolderOpen className="h-3.5 w-3.5 shrink-0 text-[var(--on-surface-muted)]" />
                <input
                  type="text"
                  value={dispatchRepo}
                  onChange={(e) => setDispatchRepo(e.target.value)}
                  placeholder="工作区仓库路径"
                  className="w-full bg-transparent font-mono text-[12px] text-[var(--on-surface)]/90 focus:outline-none"
                />
              </div>

              <div className="flex items-center gap-3">
                <label className="flex items-center gap-2 text-[var(--on-surface-variant)]">
                  <GitBranch className="h-3.5 w-3.5 text-[var(--on-surface-muted)]" />
                  <span>worktree 隔离</span>
                  <Switch checked={isolateWorktree} onCheckedChange={setIsolateWorktree} />
                </label>

                <button
                  type="button"
                  onClick={() => fileInputRef.current?.click()}
                  className="inline-flex items-center gap-1.5 rounded-full border border-[var(--hairline)] bg-[var(--surface-dim)] px-3 py-1.5 text-[12px] text-[var(--on-surface)]/84 transition-colors hover:bg-[var(--surface-active)]"
                >
                  <Paperclip className="h-3.5 w-3.5" />
                  添加附件
                </button>
                <input
                  ref={fileInputRef}
                  type="file"
                  className="hidden"
                  onChange={(e) => {
                    const file = e.target.files?.[0];
                    if (file) {
                      setAttachedFile(file.name);
                      setPopoverOpen(false);
                    }
                  }}
                />
              </div>
            </div>
          </div>
        )}

        {/* Active Context Chips inside Composer */}
        {(selectedWorker || attachedFile) && (
          <div className="mb-2 flex flex-wrap items-center gap-2 px-3">
            {selectedWorker && (
              <span
                className="inline-flex items-center gap-1.5 rounded-full border border-[var(--hairline-strong)] px-2.5 py-1 text-[12px] font-medium"
                style={{
                  backgroundColor: WORKER_META[selectedWorker].bg,
                  color: WORKER_META[selectedWorker].color,
                }}
              >
                指定派单 · {WORKER_META[selectedWorker].name}
                <button
                  type="button"
                  onClick={() => setSelectedWorker(null)}
                  className="ml-0.5 rounded-full p-0.5 hover:bg-black/20"
                  aria-label="取消指定工具"
                >
                  <X className="h-3 w-3" />
                </button>
              </span>
            )}
            {attachedFile && (
              <span className="inline-flex items-center gap-1.5 rounded-full border border-[var(--hairline)] bg-white/[0.08] px-2.5 py-1 font-mono text-[12px] text-[var(--on-surface)]/84">
                <Paperclip className="h-3 w-3" />
                {attachedFile}
                <button
                  type="button"
                  onClick={() => setAttachedFile(null)}
                  className="ml-0.5 rounded-full p-0.5 hover:bg-black/20"
                  aria-label="移除附件"
                >
                  <X className="h-3 w-3" />
                </button>
              </span>
            )}
          </div>
        )}

        {/* Centered Frosted-Glass Pill Input */}
        <div className="glass-surface flex items-end gap-2 rounded-[28px] px-2.5 py-2 transition-colors focus-within:border-white/[0.18]">
          <button
            id="composer-plus-btn"
            type="button"
            onClick={() => setPopoverOpen((v) => !v)}
            title="快捷派单或添加附件"
            aria-label="快捷派单或添加附件"
            className={cn(
              "flex h-9 w-9 shrink-0 items-center justify-center rounded-full border border-[var(--hairline)] bg-[var(--surface-dim)] text-[var(--on-surface)]/76 transition-all hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)]",
              popoverOpen && "rotate-45 bg-white/[0.14] text-[var(--on-surface)]"
            )}
          >
            <Plus className="h-4 w-4" />
          </button>

          <textarea
            id="composer-input"
            ref={textareaRef}
            rows={1}
            value={text}
            onChange={(e) => setText(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
                e.preventDefault();
                void handleSubmit();
              }
            }}
            placeholder={
              activeTask
                ? `在 ${WORKER_META[activeTask.worker].name} (${activeTask.id}) 原生会话中继续追问…`
                : selectedWorker
                ? `向 ${WORKER_META[selectedWorker].name} 下达新任务…`
                : "给 ChaoBot 发指令（如「让 Claude 补全单测」或直接追问）…"
            }
            className="my-1.5 max-h-[136px] min-h-[24px] flex-1 resize-none bg-transparent px-1.5 text-[14.5px] leading-[24px] text-[var(--on-surface)] placeholder:text-[var(--on-surface-muted)] focus:outline-none"
          />

          <div className="flex shrink-0 items-center gap-1.5">
            <button
              id="composer-voice-btn"
              type="button"
              onClick={() => {
                setVoiceNotice(true);
                window.setTimeout(() => setVoiceNotice(false), 2400);
              }}
              title="语音输入（占位，即将支持本地转写）"
              aria-label="语音输入"
              className="flex h-9 w-9 items-center justify-center rounded-full text-[var(--on-surface-variant)] transition-colors hover:bg-[var(--surface-high)] hover:text-[var(--on-surface)]"
            >
              <Mic className="h-[17px] w-[17px]" />
            </button>

            <button
              id="composer-send-btn"
              type="button"
              disabled={!text.trim()}
              onClick={() => void handleSubmit()}
              aria-label="发送消息"
              className={cn(
                "flex h-9 w-9 items-center justify-center rounded-full transition-all duration-150",
                text.trim()
                  ? "bg-[var(--btn-primary-bg)] text-[var(--btn-primary-fg)] shadow-[0_4px_16px_rgba(244,244,246,0.22)] hover:scale-[1.03] active:scale-[0.97]"
                  : "bg-[var(--surface-high)] text-[var(--on-surface-muted)]"
              )}
            >
              <ArrowUp className="h-[18px] w-[18px] stroke-[2.2]" />
            </button>
          </div>
        </div>

        {voiceNotice && (
          <p className="mt-1.5 text-center text-[11.5px] text-[var(--on-surface-muted)]">
            语音输入通道预留中，当前可直接使用文字或手机企业微信语音转文字派单。
          </p>
        )}
      </div>
    </div>
  );
}
