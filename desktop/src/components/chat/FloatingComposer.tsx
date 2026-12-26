import { useEffect, useMemo, useRef, useState } from "react";
import { ArrowUp, FolderOpen, GitBranch, Paperclip, Plus, X } from "lucide-react";
import { apiClient } from "@/services/api";
import type { WorkerKind, DshCatalog, DshOptions } from "@/types/chaobot";
import { StatusDot } from "@/components/ui/StatusDot";
import { Switch } from "@/components/ui/Switch";
import { cn, getWorkerMeta } from "@/lib/utils";
import { resolveWorkspaceContext } from "@/lib/workspaceWorkers";
import { useChaoBot } from "@/store/useChaoBotStore";

interface FloatingComposerProps {
  externalDispatchOpen: boolean;
  onExternalDispatchHandled: () => void;
}

export function FloatingComposer({
  externalDispatchOpen,
  onExternalDispatchHandled,
}: FloatingComposerProps) {
  const {
    activeSessionId,
    selectSession,
    workspaceWorkers,
    config,
    dshBridge,
    sendMessage,
    dispatchQuickTask,
  } = useChaoBot();

  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const text = drafts[activeSessionId] ?? "";
  const setText = (value: string) => setDrafts((prev) => ({ ...prev, [activeSessionId]: value }));
  const [popoverOpen, setPopoverOpen] = useState(false);
  const [manual, setManual] = useState<WorkerKind>();
  const [options, setOptions] = useState<DshOptions>({});
  const [catalog, setCatalog] = useState<DshCatalog>();
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [dispatchRepo, setDispatchRepo] = useState(config.tools.defaultRepoRoot);
  const [isolateWorktree, setIsolateWorktree] = useState(config.safety.isolateWorktreesByDefault);
  const [attachedFile, setAttachedFile] = useState<string | null>(null);
  useEffect(() => {
    setManual(undefined);
    setOptions({});
    setSettingsOpen(false);
    setAttachedFile(null);
    setPopoverOpen(false);
  }, [activeSessionId]);

  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const submittingRef = useRef(false);

  const { workspace, sessionItem, isNewSession } = useMemo(
    () => resolveWorkspaceContext(activeSessionId, workspaceWorkers),
    [activeSessionId, workspaceWorkers]
  );
  const activeTask = sessionItem?.kind === "task" ? sessionItem.task : undefined;
  const activeDshSession =
    sessionItem?.kind === "dsh_session" ? sessionItem.dshSession : undefined;
  const target = workspace?.worker ?? manual;
  const dshOptions = target === "dsh" && Object.keys(options).length ? options : undefined;
  const models = (catalog?.models ?? []).flatMap(group =>
    group.models.map(model => ({ ...model, provider: group.id, group: group.name })));
  const selectedModel = models.find(m => m.provider === options.provider && m.id === options.model);
  useEffect(() => {
    if (!settingsOpen) return;
    let cancelled = false;
    setCatalog(undefined);
    apiClient.fetchDshCatalog().then(data => {
      if (!cancelled) setCatalog(data);
    }).catch(() => { if (!cancelled) setCatalog({}); });
    return () => { cancelled = true; };
  }, [settingsOpen, dshBridge.connected]);
  const busy = activeTask?.status === "running" || activeTask?.status === "queued" ||
    activeTask?.status === "waiting_approval" || activeDshSession?.active;
  const canSendInContext = !busy && (activeSessionId === "chaobot" || Boolean(workspace));

  useEffect(() => {
    setDispatchRepo(config.tools.defaultRepoRoot);
    setIsolateWorktree(config.safety.isolateWorktreesByDefault);
  }, [config.safety.isolateWorktreesByDefault, config.tools.defaultRepoRoot]);

  useEffect(() => {
    if (externalDispatchOpen) {
      setManual("dsh");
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
    if (!trimmed || submittingRef.current || !canSendInContext) return;
    submittingRef.current = true;
    try {
      const payloadText = attachedFile ? `${trimmed}\n[附件: ${attachedFile}]` : trimmed;
      if (target && ((workspace && (isNewSession || activeDshSession)) || (manual && activeSessionId === "chaobot"))) {
        const created = await dispatchQuickTask({
          worker: target,
          prompt: payloadText,
          repoRoot: workspace?.path || dispatchRepo || config.tools.defaultRepoRoot,
          nativeSessionId: activeDshSession?.id,
          isolateWorktree: activeDshSession ? false : workspace ? config.safety.isolateWorktreesByDefault : isolateWorktree,
          dshOptions,
        });
        if (!created) return;
        if (workspace) selectSession(created.id);
        setManual(undefined);
        setOptions({});
      } else {
        await sendMessage(payloadText, { dshOptions });
      }
      setText("");
      setAttachedFile(null);
      setPopoverOpen(false);
      setSettingsOpen(false);
    } finally {
      submittingRef.current = false;
    }
  };

  const workerMeta = getWorkerMeta(target);
  const displayRepoPath = workspace?.path ?? dispatchRepo;
  const displayRepoName =
    workspace?.name ?? (dispatchRepo.split(/[\\/]/).filter(Boolean).pop() || "工作区");

  return (
    <div className="relative z-30 flex shrink-0 justify-center px-5 pt-2 pb-5">
      <div className="pointer-events-auto relative w-full max-w-[780px]">
        {/* Quick dispatch */}
        {popoverOpen && (
          <div className="glass-modal animate-modal-enter absolute inset-x-0 bottom-full mb-2.5 max-h-[46vh] overflow-auto rounded-[22px] p-4">
            <div className="mb-3 flex items-center justify-between">
              <span className="text-[13px] font-medium text-[var(--on-surface)]">
                DSH 工作区与附件
              </span>
              <button
                type="button"
                onClick={() => { setPopoverOpen(false); }}
                className="rounded-lg p-1 text-[var(--on-surface-muted)] hover:bg-[var(--surface-high)] hover:text-[var(--on-surface)]"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>

            {!manual && (
              <button type="button" className="rounded-xl bg-[var(--accent-bg)] px-3 py-2 text-sm"
                onClick={() => { setManual("dsh"); textareaRef.current?.focus(); }}>
                派单给 DSH
              </button>
            )}
            {dshBridge.workspaces.length > 0 && (
              <div className="mt-2.5 flex flex-wrap items-center gap-1.5">
                <span className="text-[11.5px] text-[var(--on-surface-muted)]">工作区：</span>
                {dshBridge.workspaces.slice(0, 6).map((ws) => (
                  <button
                    key={ws.id}
                    type="button"
                    onClick={() => {
                      setManual("dsh");
                      setDispatchRepo(ws.path);
                    }}
                    className={cn(
                      "rounded-full border px-2.5 py-0.5 text-[11.5px] transition-colors",
                      dispatchRepo === ws.path
                        ? "border-[var(--accent)]/60 bg-[var(--accent-bg)] text-[var(--accent)]"
                        : "border-[var(--hairline)] bg-[var(--surface-dim)] text-[var(--on-surface-variant)] hover:bg-[var(--surface-high)]"
                    )}
                    title={ws.path}
                  >
                    {ws.name}
                  </button>
                ))}
              </div>
            )}

            <div className="mt-3 flex flex-wrap items-center justify-between gap-3 border-t border-[var(--hairline)] pt-3 text-[12.5px]">
              <div className="flex min-w-0 flex-1 items-center gap-2 rounded-xl border border-[var(--hairline)] bg-[var(--surface-input)] px-2.5 py-1.5">
                <FolderOpen className="h-3.5 w-3.5 shrink-0 text-[var(--on-surface-muted)]" />
                <input
                  type="text"
                  value={dispatchRepo}
                  onChange={(e) => { setManual("dsh"); setDispatchRepo(e.target.value); }}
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
        {(manual || attachedFile) && (
          <div className="mb-2 flex flex-wrap items-center gap-2 px-3">
            {manual && (
              <span
                className="inline-flex items-center gap-1.5 rounded-full border border-[var(--hairline-strong)] px-2.5 py-1 text-[12px] font-medium"
                style={{
                  backgroundColor: workerMeta.bg,
                  color: workerMeta.color,
                }}
              >
                派单 · DSH
                <button
                  type="button"
                  onClick={() => setManual(undefined)}
                  className="ml-0.5 rounded-full p-0.5 hover:bg-black/20"
                  aria-label="取消指定派单"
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

        <div className="rounded-[22px] border border-[var(--hairline-strong)] bg-[var(--surface-input)] px-3 py-2.5 shadow-[0_4px_18px_rgba(0,0,0,0.08)] transition-colors focus-within:border-[var(--accent)]/60">
          <textarea
            id="composer-input"
            aria-label="消息内容"
            ref={textareaRef}
            rows={1}
            value={text}
            onChange={(e) => setText(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && e.nativeEvent.keyCode !== 229 && !e.shiftKey && !e.nativeEvent.isComposing) {
                e.preventDefault();
                void handleSubmit();
              }
            }}
            placeholder={
              busy ? "当前任务进行中，可先输入草稿…" : activeTask
                ? "继续追问…"
                : activeDshSession
                ? "继续当前 DSH 会话…"
                : isNewSession && workspace
                ? `在 ${workspace.name} 启动 ${workerMeta.name} 会话…`
                : manual
                ? `向 ${workerMeta.name} 下达新任务…`
                : "提问，或DSH 工作区与附件…"
            }
            className="my-1.5 block max-h-[136px] min-h-[24px] w-full resize-none bg-transparent px-1.5 text-[14.5px] leading-[24px] text-[var(--on-surface)] placeholder:text-[var(--on-surface-muted)] focus:outline-none"
          />

          {settingsOpen && target === "dsh" && (
            <div className="grid grid-cols-2 gap-2 border-t border-[var(--hairline)] py-2 text-xs text-[var(--on-surface-variant)] [&_select]:mt-1 [&_select]:block [&_select]:w-full [&_select]:rounded-lg [&_select]:bg-[var(--surface-high)] [&_select]:p-2">
              <label>模型
                <select value={selectedModel ? models.indexOf(selectedModel) : ""} onChange={e => {
                  const model = e.target.value ? models[Number(e.target.value)] : undefined;
                  setOptions({ ...options, provider: model?.provider, model: model?.id, reasoningEffort: undefined });
                }}>
                  <option value="">跟随会话</option>
                  {models.map((m,i) => <option key={i} value={i}>{m.group} · {m.name}</option>)}
                </select>
              </label>
              <label>推理强度
                <select disabled={!selectedModel?.reasoning?.efforts.length} value={options.reasoningEffort ?? ""}
                  onChange={e => setOptions({ ...options, reasoningEffort: e.target.value || undefined })}>
                  <option value="">{selectedModel ? "模型默认" : "请先选择模型"}</option>
                  {selectedModel?.reasoning?.efforts.map(e => <option key={e.id} value={e.id}>{e.name}</option>)}
                </select>
              </label>
              <label>权限
                <select value={options.permission ?? ""} onChange={e => setOptions({ ...options, permission: e.target.value || undefined })}>
                  <option value="">跟随会话</option>
                  {catalog?.permissions?.map(p => <option key={p.value} title={p.description} value={p.value}>{p.name}</option>)}
                </select>
              </label>
              <label>智能体团队
                <select value={String(options.agentTeams ?? "")} onChange={e => setOptions({ ...options, agentTeams: e.target.value === "" ? undefined : e.target.value === "true" })}>
                  <option value="">跟随会话</option><option value="true">开启</option><option value="false">关闭</option>
                </select>
              </label>
              <p className="col-span-2">{!catalog ? "正在读取 DSH 选项…" : !models.length || !catalog.permissions?.length ? "部分选项不可用，请检查 DSH 桥接连接。" : "发送时应用到当前会话"}</p>
            </div>
          )}
          <div className="mt-3 flex items-center gap-2">
            {activeSessionId === "chaobot" && <>
            <button
              id="composer-plus-btn"
              type="button"
              onClick={() => { setSettingsOpen(false); setPopoverOpen(v => !v); }}
              title="派单给 DSH 或添加附件"
              aria-label="派单给 DSH 或添加附件"
              className={cn(
                "flex h-9 w-9 shrink-0 items-center justify-center rounded-full border border-[var(--hairline)] bg-[var(--surface-dim)] text-[var(--on-surface)]/76 transition-all hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)]",
                popoverOpen && "rotate-45 bg-white/[0.14] text-[var(--on-surface)]"
              )}
            >
              <Plus className="h-4 w-4" />
            </button>
            <button
              type="button"
              onClick={() => { setSettingsOpen(false); setPopoverOpen(v => !v); }}
              className="flex min-w-0 items-center gap-2 rounded-lg px-2 py-1.5 text-xs text-[var(--on-surface-variant)] hover:bg-[var(--surface-high)]"
              title={displayRepoPath || "选择 DSH 工作区"}
            >
              <FolderOpen size={15} className="shrink-0" />
              <span className="max-w-40 truncate">{displayRepoName}</span>
            </button>
            </>}
            {target === "dsh" && (
              <button type="button" aria-expanded={settingsOpen} onClick={() => { setSettingsOpen(v => !v); setPopoverOpen(false); }}
                className="truncate rounded-lg px-2 py-1.5 text-xs text-[var(--on-surface-variant)] hover:bg-[var(--surface-high)]">
                {selectedModel?.name || "DSH 选项"} {settingsOpen ? "⌃" : "⌄"}
              </button>
            )}
            <span className="flex-1" />
            <span className="hidden text-xs text-[var(--on-surface-muted)] lg:inline">Shift + Enter 换行</span>
            <span className="flex min-w-0 items-center gap-1.5 px-1.5 text-xs text-[var(--on-surface-variant)]">
              {target === "dsh" && <StatusDot variant={dshBridge.connected ? "online" : "warning"} />}
              <span className="truncate">
                {activeTask || activeDshSession || isNewSession || manual
                  ? workerMeta.name
                  : config.model.modelName || "ChaoBot"}
              </span>
            </span>
            <button
              id="composer-send-btn"
              type="button"
              disabled={!text.trim() || !canSendInContext}
              onClick={() => void handleSubmit()}
              aria-label="发送消息"
              className={cn(
                "flex h-9 w-9 items-center justify-center rounded-full transition-all duration-150",
                text.trim() && canSendInContext
                  ? "bg-[var(--btn-primary-bg)] text-[var(--btn-primary-fg)] shadow-[0_4px_16px_rgba(244,244,246,0.22)] hover:scale-[1.03] active:scale-[0.97]"
                  : "bg-[var(--surface-high)] text-[var(--on-surface-muted)]"
              )}
            >
              <ArrowUp className="h-[18px] w-[18px] stroke-[2.2]" />
            </button>
          </div>
        </div>

      </div>
    </div>
  );
}
