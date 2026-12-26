import { useEffect, useMemo, useRef, useState } from "react";
import { ArrowUp } from "lucide-react";
import { apiClient } from "@/services/api";
import type { DshCatalog, DshOptions } from "@/types/chaobot";
import { StatusDot } from "@/components/ui/StatusDot";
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
  const [options, setOptions] = useState<DshOptions>({});
  const [catalog, setCatalog] = useState<DshCatalog>();
  const [settingsOpen, setSettingsOpen] = useState(false);

  useEffect(() => {
    setOptions({});
    setSettingsOpen(false);
  }, [activeSessionId]);

  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const submittingRef = useRef(false);

  const { workspace, sessionItem, isNewSession } = useMemo(
    () => resolveWorkspaceContext(activeSessionId, workspaceWorkers),
    [activeSessionId, workspaceWorkers]
  );
  const activeTask = sessionItem?.kind === "task" ? sessionItem.task : undefined;
  const activeDshSession =
    sessionItem?.kind === "dsh_session" ? sessionItem.dshSession : undefined;
  const target = workspace?.worker;
  const dshOptions = target === "dsh" && Object.keys(options).length ? options : undefined;
  const models = (catalog?.models ?? []).flatMap((group) =>
    group.models.map((model) => ({ ...model, provider: group.id, group: group.name }))
  );
  const selectedModel = models.find(
    (m) => m.provider === options.provider && m.id === options.model
  );

  useEffect(() => {
    if (!settingsOpen) return;
    let cancelled = false;
    setCatalog(undefined);
    apiClient
      .fetchDshCatalog()
      .then((data) => {
        if (!cancelled) setCatalog(data);
      })
      .catch(() => {
        if (!cancelled) setCatalog({});
      });
    return () => {
      cancelled = true;
    };
  }, [settingsOpen, dshBridge.connected]);

  const busy =
    activeTask?.status === "running" ||
    activeTask?.status === "queued" ||
    activeTask?.status === "waiting_approval" ||
    activeDshSession?.active;
  const canSendInContext = !busy && (activeSessionId === "chaobot" || Boolean(workspace));

  useEffect(() => {
    if (externalDispatchOpen) {
      textareaRef.current?.focus();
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
      if (target && workspace && (isNewSession || activeDshSession)) {
        const created = await dispatchQuickTask({
          worker: target,
          prompt: trimmed,
          repoRoot: workspace.path || config.tools.defaultRepoRoot,
          nativeSessionId: activeDshSession?.id,
          isolateWorktree: activeDshSession ? false : config.safety.isolateWorktreesByDefault,
          dshOptions,
        });
        if (!created) return;
        selectSession(created.id);
        setOptions({});
      } else {
        await sendMessage(trimmed, { dshOptions });
      }
      setText("");
      setSettingsOpen(false);
    } finally {
      submittingRef.current = false;
    }
  };

  const workerMeta = getWorkerMeta(target);

  return (
    <div className="relative z-30 flex shrink-0 justify-center px-5 pt-2 pb-5">
      <div className="pointer-events-auto relative w-full max-w-[780px]">
        <div className="rounded-[22px] border border-[var(--hairline-strong)] bg-[var(--surface-input)] px-3 py-2.5 shadow-[0_4px_18px_rgba(0,0,0,0.08)] transition-colors focus-within:border-[var(--accent)]/60">
          <textarea
            id="composer-input"
            aria-label="消息内容"
            ref={textareaRef}
            rows={1}
            value={text}
            onChange={(e) => setText(e.target.value)}
            onKeyDown={(e) => {
              if (
                e.key === "Enter" &&
                e.nativeEvent.keyCode !== 229 &&
                !e.shiftKey &&
                !e.nativeEvent.isComposing
              ) {
                e.preventDefault();
                void handleSubmit();
              }
            }}
            placeholder={
              busy
                ? "当前任务进行中，可先输入草稿…"
                : activeTask
                  ? "继续追问…"
                  : activeDshSession
                    ? "继续当前 DSH 会话…"
                    : isNewSession && workspace
                      ? `在 ${workspace.name} 启动 ${workerMeta.name} 会话…`
                      : "直接对话指挥 DSH，例如：查看工作目录、派发任务或续跑会话…"
            }
            className="my-1.5 block max-h-[136px] min-h-[24px] w-full resize-none bg-transparent px-1.5 text-[14.5px] leading-[24px] text-[var(--on-surface)] placeholder:text-[var(--on-surface-muted)] focus:outline-none"
          />

          {settingsOpen && target === "dsh" && (
            <div className="grid grid-cols-2 gap-2 border-t border-[var(--hairline)] py-2 text-xs text-[var(--on-surface-variant)] [&_select]:mt-1 [&_select]:block [&_select]:w-full [&_select]:rounded-lg [&_select]:bg-[var(--surface-high)] [&_select]:p-2">
              <label>
                模型
                <select
                  value={selectedModel ? models.indexOf(selectedModel) : ""}
                  onChange={(e) => {
                    const model = e.target.value ? models[Number(e.target.value)] : undefined;
                    setOptions({
                      ...options,
                      provider: model?.provider,
                      model: model?.id,
                      reasoningEffort: undefined,
                    });
                  }}
                >
                  <option value="">跟随会话</option>
                  {models.map((m, i) => (
                    <option key={i} value={i}>
                      {m.group} · {m.name}
                    </option>
                  ))}
                </select>
              </label>
              <label>
                推理强度
                <select
                  disabled={!selectedModel?.reasoning?.efforts.length}
                  value={options.reasoningEffort ?? ""}
                  onChange={(e) =>
                    setOptions({ ...options, reasoningEffort: e.target.value || undefined })
                  }
                >
                  <option value="">{selectedModel ? "模型默认" : "请先选择模型"}</option>
                  {selectedModel?.reasoning?.efforts.map((e) => (
                    <option key={e.id} value={e.id}>
                      {e.name}
                    </option>
                  ))}
                </select>
              </label>
              <label>
                权限
                <select
                  value={options.permission ?? ""}
                  onChange={(e) =>
                    setOptions({ ...options, permission: e.target.value || undefined })
                  }
                >
                  <option value="">跟随会话</option>
                  {catalog?.permissions?.map((p) => (
                    <option key={p.value} title={p.description} value={p.value}>
                      {p.name}
                    </option>
                  ))}
                </select>
              </label>
              <label>
                智能体团队
                <select
                  value={String(options.agentTeams ?? "")}
                  onChange={(e) =>
                    setOptions({
                      ...options,
                      agentTeams: e.target.value === "" ? undefined : e.target.value === "true",
                    })
                  }
                >
                  <option value="">跟随会话</option>
                  <option value="true">开启</option>
                  <option value="false">关闭</option>
                </select>
              </label>
              <p className="col-span-2">
                {!catalog
                  ? "正在读取 DSH 选项…"
                  : !models.length || !catalog.permissions?.length
                    ? "部分选项不可用，请检查 DSH 桥接连接。"
                    : "发送时应用到当前会话"}
              </p>
            </div>
          )}

          <div className="mt-3 flex items-center gap-2">
            {target === "dsh" && (
              <button
                type="button"
                aria-expanded={settingsOpen}
                onClick={() => setSettingsOpen((v) => !v)}
                className="truncate rounded-lg px-2 py-1.5 text-xs text-[var(--on-surface-variant)] hover:bg-[var(--surface-high)]"
              >
                {selectedModel?.name || "DSH 选项"} {settingsOpen ? "⌃" : "⌄"}
              </button>
            )}
            <span className="flex-1" />
            <span className="hidden text-xs text-[var(--on-surface-muted)] lg:inline">
              Shift + Enter 换行
            </span>
            <span className="flex min-w-0 items-center gap-1.5 px-1.5 text-xs text-[var(--on-surface-variant)]">
              {target === "dsh" && <StatusDot variant={dshBridge.connected ? "online" : "warning"} />}
              <span className="truncate">
                {activeTask || activeDshSession || isNewSession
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
