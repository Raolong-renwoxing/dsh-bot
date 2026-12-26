import { useEffect, useMemo, useRef, useState } from "react";
import { AlertCircle, ArrowUp, Check, HelpCircle, Loader2, RefreshCw, RotateCcw, ShieldAlert } from "lucide-react";
import { apiClient } from "@/services/api";
import type { DshCatalog, DshOptions } from "@/types/chaobot";
import { StatusDot } from "@/components/ui/StatusDot";
import { cn, getWorkerMeta } from "@/lib/utils";
import { getWorkspaceBasename, normalizeWorkspacePath, resolveWorkspaceContext } from "@/lib/workspaceWorkers";
import { useChaoBot } from "@/store/useChaoBotStore";

type ComposerSendState =
  | { kind: "idle" }
  | { kind: "sending" }
  | { kind: "received"; label: string }
  | { kind: "started"; label: string }
  | { kind: "blocked"; label: string }
  | { kind: "rejected"; reason: string }
  | { kind: "unknown"; reason: string };

export function FloatingComposer() {
  const {
    connectionMode,
    activeSessionId,
    selectSession,
    composerFocusTick,
    draftsBySession,
    setSessionDraft,
    clearSessionDraftIfVersion,
    tasks,
    workspaceWorkers,
    config,
    dshBridge,
    sendMessage,
    dispatchQuickTask,
    reconnectDaemon,
    refreshDshSessions,
  } = useChaoBot();

  const currentDraft = draftsBySession[activeSessionId] ?? { text: "", version: 0 };
  const text = currentDraft.text;
  const setText = (value: string) => setSessionDraft(activeSessionId, value);

  const [sendStates, setSendStates] = useState<Record<string, ComposerSendState>>({});
  const sendState = sendStates[activeSessionId] ?? { kind: "idle" };
  const [options, setOptions] = useState<DshOptions>({});
  const [catalog, setCatalog] = useState<DshCatalog>();
  const [settingsOpen, setSettingsOpen] = useState(false);

  const formRef = useRef<HTMLFormElement | null>(null);
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const activeSessionRef = useRef(activeSessionId);
  const inFlightSessionsRef = useRef<Set<string>>(new Set());
  const lastCompositionEndAtRef = useRef<number | null>(null);
  const suppressLineBreakUntilRef = useRef(0);

  activeSessionRef.current = activeSessionId;

  useEffect(() => {
    setOptions({});
    setSettingsOpen(false);
  }, [activeSessionId]);

  const { workspace, sessionItem, isNewSession } = useMemo(
    () => resolveWorkspaceContext(activeSessionId, workspaceWorkers, tasks),
    [activeSessionId, tasks, workspaceWorkers]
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

  const defaultWorkspaceLabel = useMemo(() => {
    const raw = config.tools.defaultRepoRoot.trim();
    if (!raw) return "";
    const norm = normalizeWorkspacePath(raw);
    const matched = workspaceWorkers.find((w) => normalizeWorkspacePath(w.path) === norm);
    return matched?.displayName || getWorkspaceBasename(raw) || raw;
  }, [config.tools.defaultRepoRoot, workspaceWorkers]);

  const sendTargetLabel = useMemo(() => {
    if (workspace) {
      return isNewSession
        ? `${workspace.displayName} · 新会话`
        : `${workspace.displayName} · 当前会话`;
    }
    return defaultWorkspaceLabel
      ? `主管家 · 默认工作区 ${defaultWorkspaceLabel}`
      : "主管家 · 未设默认工作区";
  }, [defaultWorkspaceLabel, isNewSession, workspace]);

  const effectivePermission = options.permission || activeDshSession?.permissionPreset;
  const nonDefaultPermission =
    effectivePermission && !["auto", "default", ""].includes(effectivePermission.toLowerCase())
      ? effectivePermission
      : undefined;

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
    activeTask?.needsReview ||
    activeTask?.status === "running" ||
    activeTask?.status === "queued" ||
    activeTask?.status === "waiting_input" ||
    activeTask?.status === "waiting_approval" ||
    Boolean(activeDshSession?.active);
  const isSending = sendState.kind === "sending";
  const canSendInContext = !busy && !isSending && (activeSessionId === "chaobot" || Boolean(workspace));

  useEffect(() => {
    if (composerFocusTick > 0) {
      const frame = window.requestAnimationFrame(() => {
        const el = textareaRef.current;
        if (!el) return;
        el.focus();
        const len = el.value.length;
        el.setSelectionRange(len, len);
      });
      return () => window.cancelAnimationFrame(frame);
    }
  }, [composerFocusTick, activeSessionId]);

  useEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    const onBeforeInput = (e: InputEvent) => {
      if (
        e.inputType === "insertLineBreak" &&
        e.timeStamp <= suppressLineBreakUntilRef.current
      ) {
        e.preventDefault();
      }
    };
    el.addEventListener("beforeinput", onBeforeInput);
    return () => el.removeEventListener("beforeinput", onBeforeInput);
  }, []);

  useEffect(() => {
    if (typeof CSS !== "undefined" && CSS.supports?.("field-sizing", "content")) {
      return;
    }
    const el = textareaRef.current;
    if (!el) return;
    if (!text) {
      el.style.height = "24px";
      return;
    }
    el.style.height = "24px";
    el.style.height = `${Math.min(el.scrollHeight, 136)}px`;
  }, [text]);

  const setSessionSendState = (sessionId: string, next: ComposerSendState) => {
    setSendStates((prev) => ({ ...prev, [sessionId]: next }));
  };

  const handleSubmit = async () => {
    const trimmed = text.trim();
    const targetSessionId = activeSessionId;
    const submittedVersion = currentDraft.version;
    if (!trimmed || !canSendInContext || inFlightSessionsRef.current.has(targetSessionId)) return;

    inFlightSessionsRef.current.add(targetSessionId);
    setSessionSendState(targetSessionId, { kind: "sending" });
    try {
      const result =
        target && workspace && (isNewSession || activeDshSession)
          ? await dispatchQuickTask({
              worker: target,
              prompt: trimmed,
              repoRoot: workspace.path || config.tools.defaultRepoRoot,
              nativeSessionId: activeDshSession?.id,
              isolateWorktree: activeDshSession ? false : config.safety.isolateWorktreesByDefault,
              dshOptions,
              sourceSessionId: targetSessionId,
            })
          : await sendMessage(trimmed, {
              sessionId: targetSessionId,
              dshOptions,
            });

      if (result.outcome === "started") {
        clearSessionDraftIfVersion(targetSessionId, submittedVersion);
        setOptions({});
        setSettingsOpen(false);
        setSessionSendState(targetSessionId, {
          kind: "started",
          label: result.message || `已接单 · ${result.task.id}`,
        });
        setSessionSendState(result.task.id, {
          kind: "started",
          label: result.message || `已接单 · ${result.task.id}`,
        });
        if (activeSessionRef.current === targetSessionId && targetSessionId !== "chaobot") {
          selectSession(result.task.id);
        }
      } else if (result.outcome === "accepted") {
        clearSessionDraftIfVersion(targetSessionId, submittedVersion);
        setOptions({});
        setSettingsOpen(false);
        setSessionSendState(targetSessionId, {
          kind: "received",
          label: result.message || (connectionMode === "demo" ? "仅预览，未执行" : "消息已收"),
        });
      } else if (result.outcome === "intercepted") {
        clearSessionDraftIfVersion(targetSessionId, submittedVersion);
        setSettingsOpen(false);
        setSessionSendState(targetSessionId, {
          kind: "blocked",
          label: result.message,
        });
      } else if (result.outcome === "unknown") {
        setSessionSendState(targetSessionId, {
          kind: "unknown",
          reason: result.reason,
        });
      } else {
        setSessionSendState(targetSessionId, {
          kind: "rejected",
          reason: result.reason,
        });
      }
    } finally {
      inFlightSessionsRef.current.delete(targetSessionId);
    }
  };

  const handleCheckStatus = async () => {
    setSessionSendState(activeSessionId, { kind: "idle" });
    await reconnectDaemon();
    refreshDshSessions();
  };

  const workerMeta = getWorkerMeta(target);

  const placeholderText = activeTask?.needsReview
    ? "请先核对上轮执行结果，草稿不会自动发送…"
    : activeTask?.status === "waiting_input"
      ? activeTask.dshReceipt?.reconciling
        ? "请在 DSH 桌面端回答，可先写草稿，不会自动发送…"
        : "等待回答（请在原聊天或 DSH 桌面端处理），可先写草稿，不会自动发送…"
      : activeTask?.status === "waiting_approval"
        ? "等待审批确认，可先写草稿，不会自动发送…"
        : busy
          ? "当前任务进行中，可先写草稿，不会自动发送…"
          : activeTask
            ? `继续在 ${workspace?.displayName ?? "当前工作区"} 追问…`
            : activeDshSession
              ? `续接 ${workspace?.displayName ?? "当前工作区"} 的此会话…`
              : isNewSession && workspace
                ? `在 ${workspace.displayName} 开始新的 ${workerMeta.name} 会话…`
                : "直接交代任务或提问，主管家会按目标工作区处理…";

  return (
    <div className="relative z-30 flex shrink-0 justify-center px-[var(--canvas-px)] pt-2 pb-[clamp(0.75rem,2.2dvh,1.25rem)]">
      <div className="chaobot-chat-stream pointer-events-auto relative w-full max-w-[min(50rem,100%)]">
        {sendState.kind === "rejected" && (
          <div
            role="alert"
            className="mb-2 flex flex-wrap items-center justify-between gap-2 rounded-[var(--r-md)] border border-[var(--coral-border)] bg-[var(--coral-bg)] px-3.5 py-2 text-[length:var(--fs-xs)] text-[var(--coral)]"
          >
            <span className="inline-flex min-w-0 items-center gap-1.5">
              <AlertCircle className="h-3.5 w-3.5 shrink-0" />
              <span className="break-words">未发送：{sendState.reason}（草稿已保留）</span>
            </span>
            <button
              type="button"
              disabled={!text.trim() || !canSendInContext}
              onClick={() => void handleSubmit()}
              className="inline-flex min-h-7 shrink-0 items-center gap-1 rounded-full border border-[var(--coral-border)] bg-[var(--surface-input)] px-2.5 py-1 text-[length:var(--fs-xs)] font-medium text-[var(--coral)] hover:opacity-90 disabled:opacity-45"
            >
              <RotateCcw className="h-3 w-3" />
              重新发送
            </button>
          </div>
        )}

        {sendState.kind === "unknown" && (
          <div
            role="alert"
            className="mb-2 flex flex-wrap items-center justify-between gap-2 rounded-[var(--r-md)] border border-[var(--amber-border)] bg-[var(--amber-bg)] px-3.5 py-2 text-[length:var(--fs-xs)] text-[var(--amber)]"
          >
            <span className="inline-flex min-w-0 items-center gap-1.5">
              <HelpCircle className="h-3.5 w-3.5 shrink-0" />
              <span className="break-words">送达未知：{sendState.reason}（草稿已保留）</span>
            </span>
            <button
              type="button"
              onClick={() => void handleCheckStatus()}
              className="inline-flex min-h-7 shrink-0 items-center gap-1 rounded-full border border-[var(--amber-border)] bg-[var(--surface-input)] px-2.5 py-1 text-[length:var(--fs-xs)] font-medium text-[var(--amber)] hover:opacity-90"
            >
              <RefreshCw className="h-3 w-3" />
              核对状态
            </button>
          </div>
        )}

        {sendState.kind === "blocked" && (
          <div
            role="status"
            className="mb-2 flex items-center gap-1.5 rounded-[var(--r-md)] border border-[var(--amber-border)] bg-[var(--amber-bg)] px-3.5 py-2 text-[length:var(--fs-xs)] text-[var(--amber)]"
          >
            <ShieldAlert className="h-3.5 w-3.5 shrink-0" />
            <span>{sendState.label}</span>
          </div>
        )}

        <form
          ref={formRef}
          onSubmit={(e) => {
            e.preventDefault();
            void handleSubmit();
          }}
          className="rounded-[var(--r-approval)] border border-[var(--hairline-strong)] bg-[var(--surface-input)] px-3 py-2.5 shadow-[0_4px_18px_rgba(0,0,0,0.08)] transition-colors focus-within:border-[var(--accent)]/60"
        >
          <label htmlFor="composer-input" className="sr-only">
            消息内容
          </label>
          <textarea
            id="composer-input"
            aria-label="消息内容"
            ref={textareaRef}
            rows={1}
            value={text}
            onChange={(e) => {
              setText(e.target.value);
              if (
                sendState.kind === "received" ||
                sendState.kind === "started" ||
                sendState.kind === "blocked"
              ) {
                setSessionSendState(activeSessionId, { kind: "idle" });
              }
            }}
            onCompositionEnd={(e) => {
              lastCompositionEndAtRef.current = e.timeStamp;
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.shiftKey) {
                e.preventDefault();
                const nearCompositionEnd =
                  lastCompositionEndAtRef.current !== null &&
                  Math.abs(e.timeStamp - lastCompositionEndAtRef.current) < 50;
                if (e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229 || nearCompositionEnd) {
                  return;
                }
                suppressLineBreakUntilRef.current = e.timeStamp + 100;
                formRef.current?.requestSubmit();
              }
            }}
            placeholder={placeholderText}
            className="composer-autosize my-1 block w-full resize-none bg-transparent px-1.5 text-[length:var(--fs-base)] leading-[1.58] text-[var(--on-surface)] placeholder:text-[var(--on-surface-muted)] focus:outline-none"
          />

          {settingsOpen && target === "dsh" && (
            <div className="chaobot-dsh-options border-t border-[var(--hairline)] py-2 text-[length:var(--fs-xs)] text-[var(--on-surface-variant)] [&_select]:mt-1 [&_select]:block [&_select]:w-full [&_select]:rounded-[var(--r-sm)] [&_select]:bg-[var(--surface-high)] [&_select]:p-2">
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
              <p className="col-span-full">
                {!catalog
                  ? "正在读取 DSH 选项…"
                  : !models.length || !catalog.permissions?.length
                    ? "部分选项不可用，请检查 DSH 桥接连接。"
                    : "发送时应用到当前会话"}
              </p>
            </div>
          )}

          <div className="mt-2 flex flex-wrap items-center gap-2">
            <span
              id="composer-target-indicator"
              title={workspace?.path || config.tools.defaultRepoRoot || sendTargetLabel}
              className="inline-flex min-h-7 min-w-0 max-w-full items-center gap-1.5 rounded-full border border-[var(--hairline)] bg-[var(--surface-dim)] px-2.5 py-1 text-[length:var(--fs-xs)] font-medium text-[var(--on-surface)] sm:max-w-[65%]"
            >
              <StatusDot
                variant={
                  connectionMode === "demo"
                    ? "warning"
                    : target === "dsh"
                      ? dshBridge.connected
                        ? "online"
                        : "warning"
                      : "online"
                }
              />
              <span className="truncate">{sendTargetLabel}</span>
            </span>

            {nonDefaultPermission && (
              <span
                title={`当前权限：${nonDefaultPermission}`}
                className="inline-flex items-center gap-1 rounded-full border border-[var(--amber-border)] bg-[var(--amber-bg)] px-2 py-0.5 font-mono text-[length:var(--fs-2xs)] font-medium text-[var(--amber)]"
              >
                <ShieldAlert className="h-3 w-3" />
                {nonDefaultPermission}
              </span>
            )}

            {target === "dsh" && (
              <button
                type="button"
                aria-expanded={settingsOpen}
                onClick={() => setSettingsOpen((v) => !v)}
                className="min-h-7 truncate rounded-[var(--r-sm)] px-2 py-1 text-[length:var(--fs-xs)] text-[var(--on-surface-variant)] hover:bg-[var(--surface-high)]"
              >
                {selectedModel?.name || "会话选项"} {settingsOpen ? "⌃" : "⌄"}
              </button>
            )}

            <span className="flex-1" />

            {sendState.kind === "sending" && (
              <span
                role="status"
                className="inline-flex items-center gap-1 text-[length:var(--fs-xs)] text-[var(--on-surface-variant)]"
              >
                <Loader2 className="h-3 w-3 animate-spin" />
                正在发送…
              </span>
            )}
            {(sendState.kind === "received" || sendState.kind === "started") && (
              <span
                role="status"
                className="inline-flex items-center gap-1 text-[length:var(--fs-xs)] text-[var(--emerald)]"
              >
                <Check className="h-3 w-3" />
                {sendState.label}
              </span>
            )}
            {sendState.kind === "idle" && connectionMode === "demo" && (
              <span className="hidden text-[length:var(--fs-2xs)] text-[var(--amber)] sm:inline">
                仅预览，不执行
              </span>
            )}

            <button
              id="composer-send-btn"
              type="submit"
              disabled={!text.trim() || !canSendInContext}
              aria-label="发送消息"
              className={cn(
                "flex min-h-9 min-w-9 shrink-0 items-center justify-center rounded-full transition-all duration-150",
                text.trim() && canSendInContext
                  ? "bg-[var(--btn-primary-bg)] text-[var(--btn-primary-fg)] shadow-[0_4px_16px_rgba(244,244,246,0.22)] hover:scale-[1.03] active:scale-[0.97]"
                  : "bg-[var(--surface-high)] text-[var(--on-surface-muted)]"
              )}
            >
              {isSending ? (
                <Loader2 className="h-4 w-4 animate-spin" />
              ) : (
                <ArrowUp className="h-[1.125rem] w-[1.125rem] stroke-[2.2]" />
              )}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}
