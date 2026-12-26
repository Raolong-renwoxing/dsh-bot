import { useEffect, useState } from "react";
import {
  ArrowLeft,
  ArrowRight,
  Bot,
  Check,
  Copy,
  Eye,
  EyeOff,
  FolderOpen,
  Loader2,
  MessageCircle,
  Moon,
  RefreshCw,
  RotateCw,
  ShieldCheck,
  Sun,
  Terminal,
  Unplug,
  Wrench,
  X,
} from "lucide-react";
import { BotAvatar } from "@/components/ui/BotAvatar";
import { ModalDialog } from "@/components/ui/ModalDialog";
import { StatusDot } from "@/components/ui/StatusDot";
import { Switch } from "@/components/ui/Switch";
import { useEyeCareTheme } from "@/lib/theme";
import { cn } from "@/lib/utils";
import { useChaoBot } from "@/store/useChaoBotStore";
import type {
  ConfigUpdatePayload,
  ConnectivityTestResult,
  HighRiskCategory,
  SettingsTab,
} from "@/types/chaobot";

const SETTINGS_TABS: { id: SettingsTab; label: string; stepIndex: number; icon: typeof Bot }[] = [
  { id: "model", label: "大模型", stepIndex: 0, icon: Bot },
  { id: "wecom", label: "企业微信", stepIndex: 1, icon: MessageCircle },
  { id: "tools", label: "DSH 桌面端", stepIndex: 2, icon: Wrench },
  { id: "safety", label: "安全审批", stepIndex: 3, icon: ShieldCheck },
];

const HIGH_RISK_OPTIONS: { id: HighRiskCategory; label: string; desc: string }[] = [
  { id: "git_push", label: "推送远端 (git push)", desc: "推送或强推本地提交至远端仓库" },
  { id: "delete_files", label: "删除文件 / 目录", desc: "rm、del、Remove-Item 或 git rm" },
  { id: "delete_branch_or_tag", label: "删除分支 / 标签", desc: "删除本地或远端 Git 分支与标签" },
  { id: "merge_branch_or_pr", label: "合并分支 / PR", desc: "git merge、rebase 或 gh pr merge" },
  { id: "destructive_git_reset", label: "破坏性重置", desc: "git reset --hard 与 git clean -f" },
];

export function SettingsWizardModal() {
  const {
    settingsOpen,
    settingsTab,
    wizardMode,
    setSettingsTab,
    closeSettings,
    config,
    dshBridge,
    dshSessions,
    daemonLogs,
    testModel,
    testWeCom,
    rescanTools,
    disconnectDsh,
    saveConfig,
    restartDaemon,
  } = useChaoBot();

  const { theme, toggleTheme } = useEyeCareTheme();

  // Form state — secrets are strictly transient in memory and cleared on close
  const [provider, setProvider] = useState(config.model.provider);
  const [baseUrl, setBaseUrl] = useState(config.model.baseUrl);
  const [modelName, setModelName] = useState(config.model.modelName);
  const [apiKeyInput, setApiKeyInput] = useState("");
  const [showApiKey, setShowApiKey] = useState(false);

  const [wecomEnabled, setWecomEnabled] = useState(config.wecom.enabled);
  const [botId, setBotId] = useState(config.wecom.botId);
  const [wecomSecretInput, setWecomSecretInput] = useState("");
  const [showWecomSecret, setShowWecomSecret] = useState(false);
  const [allowedUserId, setAllowedUserId] = useState(config.wecom.allowedUserId);

  const [defaultRepoRoot, setDefaultRepoRoot] = useState(config.tools.defaultRepoRoot);
  const [dshBridgePort, setDshBridgePort] = useState(config.tools.dshBridgePort);
  const [dshBridgeToken, setDshBridgeToken] = useState(config.tools.dshBridgeToken);

  const [requireHighRiskApproval, setRequireHighRiskApproval] = useState(
    config.safety.requireHighRiskApproval
  );
  const [isolateWorktrees, setIsolateWorktrees] = useState(config.safety.isolateWorktreesByDefault);
  const [stallTimeoutSecs, setStallTimeoutSecs] = useState(config.safety.stallTimeoutSecs);
  const [turnTimeoutSecs, setTurnTimeoutSecs] = useState(config.safety.turnTimeoutSecs);
  const [maxConcurrentTasks, setMaxConcurrentTasks] = useState(config.safety.maxConcurrentTasks);
  const [highRiskActions, setHighRiskActions] = useState<HighRiskCategory[]>(
    config.safety.highRiskActions
  );

  // Blur validation errors
  const [fieldErrors, setFieldErrors] = useState<Record<string, string>>({});

  // Connectivity probe states
  const [testingModel, setTestingModel] = useState(false);
  const [modelTestResult, setModelTestResult] = useState<ConnectivityTestResult | null>(null);

  const [testingWecom, setTestingWecom] = useState(false);
  const [wecomTestResult, setWecomTestResult] = useState<ConnectivityTestResult | null>(null);

  const [scanningTools, setScanningTools] = useState(false);
  const [copiedField, setCopiedField] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [saveFeedback, setSaveFeedback] = useState<{ ok: boolean; message: string } | null>(null);
  const [showLogs, setShowLogs] = useState(false);

  // Sync from latest masked config when modal opens; wipe transient secret inputs
  useEffect(() => {
    if (!settingsOpen) return;
    setProvider(config.model.provider);
    setBaseUrl(config.model.baseUrl);
    setModelName(config.model.modelName);
    setApiKeyInput("");
    setShowApiKey(false);

    setWecomEnabled(config.wecom.enabled);
    setBotId(config.wecom.botId);
    setWecomSecretInput("");
    setShowWecomSecret(false);
    setAllowedUserId(config.wecom.allowedUserId);

    setDefaultRepoRoot(config.tools.defaultRepoRoot);
    setDshBridgePort(config.tools.dshBridgePort || 3091);
    setDshBridgeToken(config.tools.dshBridgeToken ?? "");

    setRequireHighRiskApproval(config.safety.requireHighRiskApproval);
    setIsolateWorktrees(config.safety.isolateWorktreesByDefault);
    setStallTimeoutSecs(config.safety.stallTimeoutSecs);
    setTurnTimeoutSecs(config.safety.turnTimeoutSecs);
    setMaxConcurrentTasks(config.safety.maxConcurrentTasks);
    setHighRiskActions(config.safety.highRiskActions);

    setFieldErrors({});
    setModelTestResult(null);
    setWecomTestResult(null);
    setSaveFeedback(null);
  }, [config, settingsOpen]);

  const currentStepIdx = SETTINGS_TABS.findIndex((t) => t.id === settingsTab);
  const progressPct = ((currentStepIdx + 1) / SETTINGS_TABS.length) * 100;

  const validateField = (name: string, value: string) => {
    let err = "";
    if (name === "baseUrl") {
      if (!value.trim()) err = "请填写模型接口地址，例如 https://api.deepseek.com/v1";
      else if (!/^https?:\/\//i.test(value.trim())) err = "接口地址需以 http:// 或 https:// 开头";
    } else if (name === "modelName" && !value.trim()) {
      err = "请填写默认模型名称";
    }
    setFieldErrors((prev) => ({ ...prev, [name]: err }));
  };

  const handleCopy = async (key: string, text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopiedField(key);
      window.setTimeout(() => setCopiedField(null), 1600);
    } catch {
      // Ignore clipboard permission errors
    }
  };

  const handleTestModel = async () => {
    setTestingModel(true);
    setModelTestResult(null);
    const res = await testModel({
      provider,
      baseUrl,
      modelName,
      apiKey: apiKeyInput.trim() || undefined,
    });
    setModelTestResult(res);
    setTestingModel(false);
  };

  const handleTestWeCom = async () => {
    setTestingWecom(true);
    setWecomTestResult(null);
    try {
      setWecomTestResult(await testWeCom({
        botId: botId.trim(),
        secret: wecomSecretInput.trim() || undefined,
      }));
    } catch {
      setWecomTestResult({ ok: false, latencyMs: 0, message: "无法连接本机服务，请稍后重试" });
    } finally {
      setTestingWecom(false);
    }
  };

  const handleRescanTools = async () => {
    setScanningTools(true);
    await rescanTools();
    setScanningTools(false);
  };

  const toggleRiskCategory = (cat: HighRiskCategory) => {
    setHighRiskActions((prev) =>
      prev.includes(cat) ? prev.filter((c) => c !== cat) : [...prev, cat]
    );
  };

  const handleSave = async () => {
    if (wecomEnabled && (!botId.trim() || (!config.wecom.hasSecret && !wecomSecretInput.trim()))) {
      setSettingsTab("wecom");
      setSaveFeedback({ ok: false, message: "启用企业微信需要填写 Bot ID 和 Secret ID" });
      return;
    }
    setSaving(true);
    setSaveFeedback(null);
    const payload: ConfigUpdatePayload = {
      model: {
        provider,
        baseUrl: baseUrl.trim(),
        modelName: modelName.trim(),
        apiKey: apiKeyInput.trim() || undefined,
      },
      wecom: {
        enabled: wecomEnabled,
        botId: botId.trim(),
        secret: wecomSecretInput.trim() || undefined,
        allowedUserId: allowedUserId.trim() || "*",
      },
      tools: {
        defaultWorker: "dsh",
        defaultRepoRoot: defaultRepoRoot.trim(),
        dshBridgePort: Math.max(1024, Math.min(65535, Number(dshBridgePort) || 3091)),
        dshBridgeToken: dshBridgeToken.trim(),
      },
      safety: {
        requireHighRiskApproval,
        isolateWorktreesByDefault: isolateWorktrees,
        stallTimeoutSecs: Math.max(30, Number(stallTimeoutSecs) || 180),
        turnTimeoutSecs: Math.max(0, Number(turnTimeoutSecs) || 1800),
        maxConcurrentTasks: Math.min(8, Math.max(1, Number(maxConcurrentTasks) || 3)),
        highRiskActions,
      },
    };

    const res = await saveConfig(payload);
    setSaving(false);
    setSaveFeedback(res);
    if (res.ok) {
      setApiKeyInput("");
      setWecomSecretInput("");
      if (wizardMode) {
        window.setTimeout(() => closeSettings(), 550);
      }
    }
  };

  const runningSessionsCount = dshSessions.filter((s) => s.active).length;

  return (
    <ModalDialog
      open={settingsOpen}
      onClose={closeSettings}
      ariaLabelledBy="settings-modal-title"
      className="m-auto w-[min(45rem,calc(100dvw-1.5rem))]"
    >
      <div className="glass-modal chaobot-modal-container relative flex max-h-[90dvh] w-full flex-col overflow-hidden rounded-[var(--r-modal)]">
        {/* Hairline Top Progress Bar when in 4-Step Onboarding Wizard Mode */}
        {wizardMode && (
          <div className="h-[2.5px] w-full bg-[var(--surface-high)]">
            <div
              className="h-full bg-[var(--accent)] transition-all duration-200 ease-[cubic-bezier(0.22,1,0.36,1)]"
              style={{ width: `${progressPct}%` }}
            />
          </div>
        )}

        {/* Modal Header */}
        <div className="flex flex-wrap items-start justify-between gap-3 border-b border-[var(--hairline)] px-4 py-3.5 sm:px-6 sm:py-4">
          <div className="min-w-0 flex-1">
            <h1 id="settings-modal-title" className="text-[length:var(--fs-md)] font-medium text-[var(--on-surface)]">
              {wizardMode
                ? `欢迎使用 ChaoBot · 4 步开箱向导 (${currentStepIdx + 1}/4)`
                : "ChaoBot 设置"}
            </h1>
            <p className="mt-0.5 text-[length:var(--fs-xs)] text-[var(--on-surface-variant)]">
              {wizardMode
                ? "无需命令行即可跑通模型、企业微信与本机 DSH 桌面端桥接，所有密钥仅保存在本地。"
                : "修改保存时自动执行探活校验，异常将自动回滚至上一可用版本。"}
            </p>
          </div>
          <div className="flex shrink-0 items-center gap-2">
            <button
              id="toggle-eyecare-theme-btn"
              type="button"
              onClick={toggleTheme}
              title={theme === "warm-dark" ? "切换为暖纸护眼浅色" : "切换为暖墨护眼深色"}
              aria-label="切换护眼配色主题"
              className="inline-flex min-h-8 items-center gap-1.5 rounded-full border border-[var(--hairline)] bg-[var(--surface-dim)] px-3 py-1 text-[length:var(--fs-xs)] text-[var(--on-surface-variant)] transition-colors hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)]"
            >
              {theme === "warm-dark" ? (
                <>
                  <Sun className="h-3.5 w-3.5 shrink-0" />
                  <span>浅色护眼</span>
                </>
              ) : (
                <>
                  <Moon className="h-3.5 w-3.5 shrink-0" />
                  <span>深色护眼</span>
                </>
              )}
            </button>
            <button
              id="close-settings-btn"
              type="button"
              onClick={closeSettings}
              aria-label="关闭设置浮层"
              className="flex min-h-8 min-w-8 items-center justify-center rounded-full border border-[var(--hairline)] bg-[var(--surface-dim)] text-[var(--on-surface-variant)] transition-colors hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)]"
            >
              <X className="h-4 w-4" />
            </button>
          </div>
        </div>

        {/* Top 4-Tab Segmented Bar */}
        <div className="border-b border-[var(--hairline)] px-4 py-2.5 sm:px-6 sm:py-3">
          <div className="chaobot-settings-tabs rounded-[var(--r-card)] border border-[var(--hairline)] bg-[var(--surface-card)] p-1">
            {SETTINGS_TABS.map((tab) => {
              const Icon = tab.icon;
              const active = settingsTab === tab.id;
              return (
                <button
                  key={tab.id}
                  id={`settings-tab-${tab.id}`}
                  type="button"
                  onClick={() => setSettingsTab(tab.id)}
                  className={cn(
                    "flex min-h-9 items-center justify-center gap-1.5 rounded-[var(--r-sm)] px-2.5 py-1.5 text-[length:var(--fs-sm)] font-medium transition-all",
                    active
                      ? "bg-[var(--surface-active)] text-[var(--on-surface)] shadow-[inset_0_1px_0_rgba(255,255,255,0.12)]"
                      : "text-[var(--on-surface-variant)] hover:bg-[var(--surface-dim)] hover:text-[var(--on-surface)]/90"
                  )}
                >
                  <Icon className="h-3.5 w-3.5 shrink-0" />
                  <span className="truncate">{tab.label}</span>
                </button>
              );
            })}
          </div>
        </div>

        {/* Scrollable Body */}
        <div className="min-h-0 flex-1 overflow-y-auto px-4 py-4 sm:px-6 sm:py-5">
          {/* TAB 1: 大模型 */}
          {settingsTab === "model" && (
            <div className="flex flex-col gap-4">
              <div className="flex flex-wrap items-center justify-between gap-3 rounded-[var(--r-card)] border border-[var(--hairline)] bg-[var(--surface-card)] px-4 py-3">
                <div className="min-w-0 flex-1">
                  <p className="text-[length:var(--fs-sm)] font-medium text-[var(--on-surface)]">主控模型连通性</p>
                  <p className="text-[length:var(--fs-xs)] text-[var(--on-surface-variant)]">
                    负责理解你的中文意图、区分会话查询与任务派发，并协同本机 DSH 桌面端
                  </p>
                </div>
                <ProbeButton
                  id="test-model-btn"
                  loading={testingModel}
                  result={modelTestResult}
                  label="一键检测"
                  onClick={() => void handleTestModel()}
                />
              </div>

              {modelTestResult && !modelTestResult.ok && (
                <InlineProbeAlert message={modelTestResult.message} hint={modelTestResult.fixHint} />
              )}

              <div className="grid grid-cols-1 gap-3.5 sm:grid-cols-2">
                <Field label="服务商协议">
                  <select
                    value={provider}
                    onChange={(e) => setProvider(e.target.value)}
                    className="w-full rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-elevated)] px-3 py-2 text-[length:var(--fs-sm)] text-[var(--on-surface)] focus:border-[var(--accent)]/60 focus:outline-none"
                  >
                    <option value="openai-compatible">OpenAI 兼容（DeepSeek / 自建）</option>
                    <option value="anthropic">Anthropic (Claude)</option>
                    <option value="openai">OpenAI 官方</option>
                    <option value="openrouter">OpenRouter</option>
                  </select>
                </Field>

                <Field label="默认模型名称" error={fieldErrors.modelName}>
                  <input
                    value={modelName}
                    onChange={(e) => setModelName(e.target.value)}
                    onBlur={() => validateField("modelName", modelName)}
                    placeholder="deepseek-chat"
                    className="w-full rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-input)] px-3 py-2 font-mono text-[length:var(--fs-sm)] text-[var(--on-surface)] placeholder:text-[var(--on-surface-muted)] focus:border-[var(--accent)]/60 focus:outline-none"
                  />
                </Field>
              </div>

              <Field label="API 接口地址 (Base URL)" error={fieldErrors.baseUrl}>
                <input
                  value={baseUrl}
                  onChange={(e) => setBaseUrl(e.target.value)}
                  onBlur={() => validateField("baseUrl", baseUrl)}
                  placeholder="https://api.deepseek.com/v1"
                  className="w-full rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-input)] px-3 py-2 font-mono text-[length:var(--fs-sm)] text-[var(--on-surface)] placeholder:text-[var(--on-surface-muted)] focus:border-[var(--accent)]/60 focus:outline-none"
                />
              </Field>

              <Field
                label="API Key（留空保持当前已保存密钥，绝不写入前端本地存储）"
                hint={config.model.hasApiKey ? `当前已安全存储：${config.model.maskedApiKey}` : undefined}
              >
                <div className="relative">
                  <input
                    type={showApiKey ? "text" : "password"}
                    autoComplete="off"
                    value={apiKeyInput}
                    onChange={(e) => setApiKeyInput(e.target.value)}
                    placeholder={
                      config.model.hasApiKey
                        ? "••••••••••••••••（留空则保留原密钥）"
                        : "粘贴你的模型 API Key"
                    }
                    className="w-full rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-input)] py-2 pr-10 pl-3 font-mono text-[length:var(--fs-sm)] text-[var(--on-surface)] placeholder:text-[var(--on-surface-muted)] focus:border-[var(--accent)]/60 focus:outline-none"
                  />
                  <button
                    type="button"
                    onClick={() => setShowApiKey((v) => !v)}
                    aria-label={showApiKey ? "隐藏输入" : "显示新输入"}
                    className="absolute top-1/2 right-2 -translate-y-1/2 rounded-[var(--r-xs)] p-1 text-[var(--on-surface-muted)] hover:text-[var(--on-surface)]"
                  >
                    {showApiKey ? <EyeOff className="h-4 w-4" /> : <Eye className="h-4 w-4" />}
                  </button>
                </div>
              </Field>
            </div>
          )}

          {/* TAB 2: 企业微信 */}
          {settingsTab === "wecom" && (
            <div className="flex flex-col gap-4">
              <div className="flex flex-wrap items-center justify-between gap-3 rounded-[var(--r-card)] border border-[var(--hairline)] bg-[var(--surface-card)] px-4 py-3">
                <div className="flex min-w-0 flex-1 items-center gap-3">
                  <Switch checked={wecomEnabled} onCheckedChange={setWecomEnabled} ariaLabel="启用企业微信长连接" />
                  <div className="min-w-0">
                    <p className="text-[length:var(--fs-sm)] font-medium text-[var(--on-surface)]">
                      企业微信智能机器人（按需启用）
                    </p>
                    <p className="text-[length:var(--fs-xs)] text-[var(--on-surface-variant)]">
                      未启用不影响桌面端使用；启用后私聊与群聊各自保持上下文
                    </p>
                  </div>
                </div>
                <ProbeButton
                  id="test-wecom-btn"
                  loading={testingWecom}
                  result={wecomTestResult}
                  label="测试连接"
                  onClick={() => void handleTestWeCom()}
                />
              </div>

              {wecomTestResult && !wecomTestResult.ok && (
                <InlineProbeAlert message={wecomTestResult.message} />
              )}

              <Field label="Bot ID">
                <input
                  value={botId}
                  onChange={(e) => { setBotId(e.target.value); setWecomTestResult(null); }}
                  placeholder="chaobot_ws_prod"
                  className="w-full rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-input)] px-3 py-2 font-mono text-[length:var(--fs-sm)] text-[var(--on-surface)] focus:border-[var(--accent)]/60 focus:outline-none"
                />
              </Field>

              <Field
                label="Secret ID"
                hint={config.wecom.hasSecret ? "已保存在本机，留空保留原值" : undefined}
              >
                <div className="relative">
                  <input
                    type={showWecomSecret ? "text" : "password"}
                    autoComplete="off"
                    value={wecomSecretInput}
                    onChange={(e) => { setWecomSecretInput(e.target.value); setWecomTestResult(null); }}
                    placeholder={
                      config.wecom.hasSecret ? "••••••••••••••••••••（留空保留原值）" : "粘贴机器人 Secret ID"
                    }
                    className="w-full rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-input)] py-2 pr-10 pl-3 font-mono text-[length:var(--fs-sm)] text-[var(--on-surface)] placeholder:text-[var(--on-surface-muted)] focus:border-[var(--accent)]/60 focus:outline-none"
                  />
                  <button
                    type="button"
                    onClick={() => setShowWecomSecret((v) => !v)}
                    aria-label={showWecomSecret ? "隐藏输入" : "显示新输入"}
                    className="absolute top-1/2 right-2 -translate-y-1/2 rounded-[var(--r-xs)] p-1 text-[var(--on-surface-muted)] hover:text-[var(--on-surface)]"
                  >
                    {showWecomSecret ? <EyeOff className="h-4 w-4" /> : <Eye className="h-4 w-4" />}
                  </button>
                </div>
              </Field>
              <details className="text-[length:var(--fs-sm)] text-[var(--on-surface-variant)]">
                <summary className="cursor-pointer">
                  企业白名单 · {allowedUserId.trim() && allowedUserId.trim() !== "*" ? allowedUserId : "所有人"}
                </summary>
                <input
                  aria-label="限制企业微信 UserID"
                  value={allowedUserId === "*" ? "" : allowedUserId}
                  onChange={(e) => setAllowedUserId(e.target.value)}
                  placeholder="留空允许所有人，填写 UserID 可限制为指定成员"
                  className="mt-3 w-full rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-input)] p-2.5 text-[length:var(--fs-sm)]"
                />
              </details>
            </div>
          )}

          {/* TAB 3: DSH 桌面端桥接 */}
          {settingsTab === "tools" && (
            <div className="flex flex-col gap-4">
              <div
                className={cn(
                  "rounded-[var(--r-card)] border p-4",
                  dshBridge.connected
                    ? "border-[var(--emerald-border)] bg-[var(--emerald-bg)]/55"
                    : "border-[var(--amber-border)] bg-[var(--amber-bg)]/60"
                )}
              >
                <div className="flex flex-wrap items-center justify-between gap-3">
                  <div className="flex min-w-0 items-center gap-3">
                    <BotAvatar kind="dsh" size="sm" />
                    <div className="min-w-0">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="text-[length:var(--fs-base)] font-medium text-[var(--on-surface)]">
                          DSH 桌面端桥接 (DeepSeek Harness Desktop)
                        </span>
                        <span
                          className={cn(
                            "inline-flex items-center gap-1.5 rounded-full px-2.5 py-0.5 text-[length:var(--fs-2xs)] font-medium",
                            dshBridge.connected
                              ? "bg-[var(--emerald-bg)] text-[var(--emerald)]"
                              : "bg-[var(--amber-bg)] text-[var(--amber)]"
                          )}
                        >
                          <StatusDot variant={dshBridge.connected ? "online" : "warning"} />
                          {dshBridge.connected ? "已桥接" : "等待连入"}
                        </span>
                      </div>
                      <p className="mt-0.5 text-[length:var(--fs-xs)] text-[var(--on-surface-variant)]">
                        {dshBridge.detail}
                      </p>
                    </div>
                  </div>

                  <div className="flex flex-wrap items-center gap-2">
                    <button
                      id="rescan-tools-btn"
                      type="button"
                      disabled={scanningTools}
                      onClick={() => void handleRescanTools()}
                      className="inline-flex min-h-8 items-center gap-1.5 rounded-full border border-[var(--hairline-strong)] bg-[var(--surface-high)] px-3 py-1.5 text-[length:var(--fs-xs)] font-medium text-[var(--on-surface)] transition-colors hover:bg-[var(--surface-active)] disabled:opacity-50"
                    >
                      <RefreshCw className={cn("h-3.5 w-3.5", scanningTools && "animate-spin")} />
                      {scanningTools ? "刷新中…" : "刷新状态"}
                    </button>
                    {dshBridge.connected && (
                      <button
                        type="button"
                        onClick={() => void disconnectDsh()}
                        className="inline-flex min-h-8 items-center gap-1 rounded-full border border-[var(--coral-border)] bg-[var(--coral-bg)] px-3 py-1.5 text-[length:var(--fs-xs)] font-medium text-[var(--coral)] transition-opacity hover:opacity-90"
                      >
                        <Unplug className="h-3.5 w-3.5" />
                        断开
                      </button>
                    )}
                  </div>
                </div>

                {dshBridge.connected && (
                  <div className="mt-3 flex flex-wrap items-center gap-3 border-t border-[var(--hairline)] pt-2.5 text-[length:var(--fs-xs)] text-[var(--on-surface-variant)]">
                    <span>工作区：{dshBridge.workspaceCount} 个</span>
                    <span>·</span>
                    <span>运行中会话：{runningSessionsCount} 个</span>
                    <span>·</span>
                    <span className="font-mono text-[length:var(--fs-2xs)]">
                      总会话：{dshSessions.length} 个
                    </span>
                  </div>
                )}
              </div>

              <div className="rounded-[var(--r-card)] border border-[var(--hairline)] bg-[var(--surface-card)] p-4">
                <p className="text-[length:var(--fs-sm)] font-medium text-[var(--on-surface)]">
                  连接本机 DSH Desktop（Cordis 薄桥接插件）
                </p>
                <p className="mt-1 text-[length:var(--fs-xs)] leading-relaxed text-[var(--on-surface-variant)]">
                  连接后，每个工作区会作为独立 Worker Bot 出现在侧栏并挂载多个会话，也可直接在主对话里询问任意工作区的进展与对话内容。插件会自动读取 <code className="font-mono">$DSH_HOME/dsh-bot/app-config.json</code> 并反向连入下方回环地址，自动同步工作区、运行中的会话与执行流。
                </p>

                <div className="mt-3 flex flex-col gap-2.5">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="w-16 shrink-0 text-[length:var(--fs-xs)] text-[var(--on-surface-muted)]">
                      桥接地址
                    </span>
                    <input
                      readOnly
                      value={dshBridge.bridgeUrl}
                      className="min-w-[10rem] flex-1 rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-input)] px-2.5 py-1.5 font-mono text-[length:var(--fs-xs)] text-[var(--on-surface)]"
                    />
                    <button
                      type="button"
                      onClick={() => void handleCopy("bridgeUrl", dshBridge.bridgeUrl)}
                      className="inline-flex min-h-8 shrink-0 items-center gap-1 rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-dim)] px-2.5 py-1.5 text-[length:var(--fs-xs)] text-[var(--on-surface-variant)] hover:bg-[var(--surface-high)]"
                    >
                      {copiedField === "bridgeUrl" ? (
                        <Check className="h-3.5 w-3.5 text-[var(--emerald)]" />
                      ) : (
                        <Copy className="h-3.5 w-3.5" />
                      )}
                      {copiedField === "bridgeUrl" ? "已复制" : "复制"}
                    </button>
                  </div>

                  <div className="flex flex-wrap items-center gap-2">
                    <span className="w-16 shrink-0 text-[length:var(--fs-xs)] text-[var(--on-surface-muted)]">
                      插件路径
                    </span>
                    <input
                      readOnly
                      value={dshBridge.pluginPathHint}
                      className="min-w-[10rem] flex-1 rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-input)] px-2.5 py-1.5 font-mono text-[length:var(--fs-xs)] text-[var(--on-surface)]"
                    />
                    <button
                      type="button"
                      onClick={() => void handleCopy("pluginPath", dshBridge.pluginPathHint)}
                      className="inline-flex min-h-8 shrink-0 items-center gap-1 rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-dim)] px-2.5 py-1.5 text-[length:var(--fs-xs)] text-[var(--on-surface-variant)] hover:bg-[var(--surface-high)]"
                    >
                      {copiedField === "pluginPath" ? (
                        <Check className="h-3.5 w-3.5 text-[var(--emerald)]" />
                      ) : (
                        <Copy className="h-3.5 w-3.5" />
                      )}
                      {copiedField === "pluginPath" ? "已复制" : "复制"}
                    </button>
                  </div>
                </div>

                <ol className="mt-3 list-decimal space-y-1 pl-4 text-[length:var(--fs-xs)] leading-relaxed text-[var(--on-surface-muted)]">
                  <li>打开 DSH Desktop 左侧「插件」→「添加插件」，粘贴上方本地目录路径并安装。</li>
                  <li>安装完成后点击「立即启用」（如提示需要重启则重启 DSH Desktop）。</li>
                  <li>启用后会自动连入本应用，直接在主对话询问「我的 dsh 当前有哪些运行的会话」即可验证。</li>
                </ol>
              </div>

              {dshBridge.connected && (dshBridge.workspaces.length > 0 || dshSessions.length > 0) && (
                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <div className="rounded-[var(--r-md)] border border-[var(--hairline)] bg-[var(--surface-card)] p-3">
                    <p className="mb-2 flex items-center gap-1.5 text-[length:var(--fs-xs)] font-medium text-[var(--on-surface)]">
                      <FolderOpen className="h-3.5 w-3.5 text-[var(--accent)]" />
                      已同步工作区 ({dshBridge.workspaces.length})
                    </p>
                    <div className="flex max-h-28 flex-col gap-1.5 overflow-y-auto">
                      {dshBridge.workspaces.map((ws) => (
                        <div
                          key={ws.id}
                          className="rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-dim)] px-2.5 py-1.5 text-[length:var(--fs-xs)]"
                        >
                          <p className="truncate font-medium text-[var(--on-surface)]">{ws.name}</p>
                          <p className="truncate font-mono text-[length:var(--fs-2xs)] text-[var(--on-surface-muted)]">
                            {ws.path}
                          </p>
                        </div>
                      ))}
                    </div>
                  </div>

                  <div className="rounded-[var(--r-md)] border border-[var(--hairline)] bg-[var(--surface-card)] p-3">
                    <p className="mb-2 text-[length:var(--fs-xs)] font-medium text-[var(--on-surface)]">
                      DSH 桌面端会话 ({runningSessionsCount} 运行中 / {dshSessions.length})
                    </p>
                    <div className="flex max-h-28 flex-col gap-1.5 overflow-y-auto">
                      {dshSessions.length === 0 ? (
                        <p className="py-3 text-center text-[length:var(--fs-xs)] text-[var(--on-surface-muted)]">
                          暂无活跃会话
                        </p>
                      ) : (
                        dshSessions.slice(0, 8).map((s) => (
                          <div
                            key={s.id}
                            className="flex items-center justify-between gap-2 rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-dim)] px-2.5 py-1.5 text-[length:var(--fs-xs)]"
                          >
                            <span className="flex min-w-0 items-center gap-1.5">
                              <StatusDot variant={s.active ? "running" : "muted"} />
                              <span className="truncate text-[var(--on-surface)]">{s.title}</span>
                            </span>
                            <span className="shrink-0 font-mono text-[length:var(--fs-2xs)] text-[var(--on-surface-muted)]">
                              {s.active ? "运行中" : "空闲"}
                            </span>
                          </div>
                        ))
                      )}
                    </div>
                  </div>
                </div>
              )}

              <Field
                label="默认工作目录"
                hint="通过主管家或企业微信交代任务且未指定目录时，默认在此工作区执行。"
              >
                <input
                  value={defaultRepoRoot}
                  onChange={(e) => setDefaultRepoRoot(e.target.value)}
                  placeholder="例如 E:\dsh-bot"
                  className="w-full rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-input)] px-3 py-2 font-mono text-[length:var(--fs-xs)] text-[var(--on-surface)] placeholder:text-[var(--on-surface-muted)] focus:border-[var(--accent)]/60 focus:outline-none"
                />
              </Field>

              <details
                open={!dshBridge.connected}
                className="chaobot-disclosure rounded-[var(--r-card)] border border-[var(--hairline)] bg-[var(--surface-card)] p-4"
              >
                <summary className="cursor-pointer text-[length:var(--fs-sm)] font-medium text-[var(--on-surface)]">
                  连接详情、端口配置与本机诊断
                </summary>

                <div className="mt-3 flex flex-col gap-3">
                  <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                    <Field label="DSH 桥接端口">
                      <input
                        type="number"
                        value={dshBridgePort}
                        onChange={(e) => setDshBridgePort(Number(e.target.value))}
                        className="tnum w-full rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-input)] px-3 py-2 font-mono text-[length:var(--fs-sm)] text-[var(--on-surface)]"
                      />
                    </Field>
                    <Field label="桥接 Token（可选，留空免鉴权）">
                      <input
                        value={dshBridgeToken}
                        onChange={(e) => setDshBridgeToken(e.target.value)}
                        placeholder="与 app-config.json 保持一致"
                        className="w-full rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-input)] px-3 py-2 font-mono text-[length:var(--fs-xs)] text-[var(--on-surface)] placeholder:text-[var(--on-surface-muted)]"
                      />
                    </Field>
                  </div>

                  <div className="rounded-[var(--r-md)] border border-[var(--hairline)] bg-[var(--surface-dim)] p-3">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <span className="inline-flex items-center gap-2 text-[length:var(--fs-xs)] font-medium text-[var(--on-surface)]/88">
                        <Terminal className="h-3.5 w-3.5 text-[var(--accent)]" />
                        ChaoBot 本机后端服务日志
                      </span>
                      <div className="flex flex-wrap items-center gap-2">
                        <button
                          type="button"
                          onClick={() => setShowLogs((v) => !v)}
                          className="min-h-7 rounded-full border border-[var(--hairline)] px-3 py-1 text-[length:var(--fs-xs)] text-[var(--on-surface-variant)] hover:bg-[var(--surface-high)]"
                        >
                          {showLogs ? "隐藏日志" : "查看最近日志"}
                        </button>
                        <button
                          type="button"
                          onClick={() => void restartDaemon()}
                          className="inline-flex min-h-7 items-center gap-1 rounded-full border border-[var(--hairline)] bg-[var(--surface-input)] px-3 py-1 text-[length:var(--fs-xs)] text-[var(--on-surface)]/88 hover:bg-[var(--surface-active)]"
                        >
                          <RotateCw className="h-3 w-3" />
                          刷新服务
                        </button>
                      </div>
                    </div>
                    {showLogs && (
                      <pre className="mt-3 max-h-36 overflow-y-auto rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-code)] p-3 font-mono text-[length:var(--fs-2xs)] leading-[1.6] text-[var(--on-surface-variant)]">
                        {daemonLogs.join("\n")}
                      </pre>
                    )}
                  </div>
                </div>
              </details>
            </div>
          )}

          {/* TAB 4: 安全审批 */}
          {settingsTab === "safety" && (
            <div className="flex flex-col gap-4">
              <div className="flex flex-wrap items-center justify-between gap-3 rounded-[var(--r-card)] border border-[var(--amber-border)] bg-[var(--amber-bg)] px-4 py-3.5">
                <div className="min-w-0 flex-1">
                  <p className="text-[length:var(--fs-sm)] font-medium text-[var(--on-surface)]">高风险操作强制二次审批</p>
                  <p className="mt-0.5 text-[length:var(--fs-xs)] text-[var(--on-surface-variant)]">
                    常规编码、读代码、跑测试自动执行；触发下方高风险动作必须经你确认放行
                  </p>
                </div>
                <Switch
                  checked={requireHighRiskApproval}
                  onCheckedChange={setRequireHighRiskApproval}
                  ariaLabel="启用高风险操作强制审批"
                />
              </div>

              <div className="flex flex-wrap items-center justify-between gap-3 rounded-[var(--r-card)] border border-[var(--hairline)] bg-[var(--surface-card)] px-4 py-3">
                <div className="min-w-0 flex-1">
                  <p className="text-[length:var(--fs-sm)] font-medium text-[var(--on-surface)]">
                    并发任务默认启用 Git Worktree 隔离
                  </p>
                  <p className="mt-0.5 text-[length:var(--fs-xs)] text-[var(--on-surface-variant)]">
                    为每个派发给 DSH 桌面端的写代码任务自动创建独立分支目录，避免改动互相干扰
                  </p>
                </div>
                <Switch
                  checked={isolateWorktrees}
                  onCheckedChange={setIsolateWorktrees}
                  ariaLabel="启用 worktree 隔离"
                />
              </div>

              <div>
                <p className="mb-2 text-[length:var(--fs-sm)] font-medium text-[var(--on-surface)]/82">拦截动作清单</p>
                <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                  {HIGH_RISK_OPTIONS.map((opt) => {
                    const checked = highRiskActions.includes(opt.id);
                    return (
                      <button
                        key={opt.id}
                        type="button"
                        onClick={() => toggleRiskCategory(opt.id)}
                        className={cn(
                          "flex items-start gap-2.5 rounded-[var(--r-md)] border p-3 text-left transition-colors",
                          checked
                            ? "border-[var(--amber-border)] bg-[var(--amber-bg)]"
                            : "border-[var(--hairline)] bg-[var(--surface-card)] opacity-65 hover:opacity-100"
                        )}
                      >
                        <span
                          className={cn(
                            "mt-0.5 flex h-4 w-4 shrink-0 items-center justify-center rounded-[5px] border",
                            checked
                              ? "border-[#fbbf24] bg-[#fbbf24] text-[#14110b]"
                              : "border-white/25 bg-transparent"
                          )}
                        >
                          {checked && <Check className="h-3 w-3 stroke-[2.8]" />}
                        </span>
                        <div className="min-w-0">
                          <p className="text-[length:var(--fs-sm)] font-medium text-[var(--on-surface)]">{opt.label}</p>
                          <p className="text-[length:var(--fs-2xs)] text-[var(--on-surface-muted)]">{opt.desc}</p>
                        </div>
                      </button>
                    );
                  })}
                </div>
              </div>

              <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
                <Field label="卡死静默提醒阈值 (秒)">
                  <input
                    type="number"
                    min={30}
                    value={stallTimeoutSecs}
                    onChange={(e) => setStallTimeoutSecs(Number(e.target.value))}
                    className="tnum w-full rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-input)] px-3 py-2 font-mono text-[length:var(--fs-sm)] text-[var(--on-surface)]"
                  />
                </Field>
                <Field label="单轮超时上限 (秒, 0不限)">
                  <input
                    type="number"
                    min={0}
                    value={turnTimeoutSecs}
                    onChange={(e) => setTurnTimeoutSecs(Number(e.target.value))}
                    className="tnum w-full rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-input)] px-3 py-2 font-mono text-[length:var(--fs-sm)] text-[var(--on-surface)]"
                  />
                </Field>
                <Field label="最大并发任务上限">
                  <input
                    type="number"
                    min={1}
                    max={8}
                    value={maxConcurrentTasks}
                    onChange={(e) => setMaxConcurrentTasks(Number(e.target.value))}
                    className="tnum w-full rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-input)] px-3 py-2 font-mono text-[length:var(--fs-sm)] text-[var(--on-surface)]"
                  />
                </Field>
              </div>
            </div>
          )}

          {/* Atomic Save Feedback */}
          {saveFeedback && (
            <div
              className={cn(
                "mt-4 rounded-[var(--r-md)] border px-3.5 py-2.5 text-[length:var(--fs-sm)]",
                saveFeedback.ok
                  ? "border-[var(--emerald-border)] bg-[var(--emerald-bg)] text-[var(--emerald)]"
                  : "border-[var(--coral-border)] bg-[var(--coral-bg)] text-[var(--coral)]"
              )}
            >
              {saveFeedback.message}
            </div>
          )}
        </div>

        {/* Footer */}
        <div className="flex flex-wrap items-center justify-between gap-3 border-t border-[var(--hairline)] px-4 py-3.5 sm:px-6 sm:py-4">
          {wizardMode ? (
            <>
              <button
                type="button"
                disabled={currentStepIdx === 0}
                onClick={() => setSettingsTab(SETTINGS_TABS[Math.max(0, currentStepIdx - 1)].id)}
                className="inline-flex min-h-9 items-center gap-1.5 rounded-full border border-[var(--hairline-strong)] px-4 py-2 text-[length:var(--fs-sm)] text-[var(--on-surface)]/82 transition-colors hover:bg-[var(--surface-high)] disabled:opacity-35"
              >
                <ArrowLeft className="h-3.5 w-3.5" />
                上一步
              </button>

              {currentStepIdx < SETTINGS_TABS.length - 1 ? (
                <button
                  id="wizard-next-btn"
                  type="button"
                  onClick={() => setSettingsTab(SETTINGS_TABS[currentStepIdx + 1].id)}
                  className="inline-flex min-h-9 items-center gap-1.5 rounded-full bg-[var(--btn-primary-bg)] px-5 py-2 text-[length:var(--fs-sm)] font-medium text-[var(--btn-primary-fg)] transition-transform hover:scale-[1.01]"
                >
                  下一步：{SETTINGS_TABS[currentStepIdx + 1].label}
                  <ArrowRight className="h-3.5 w-3.5" />
                </button>
              ) : (
                <button
                  id="wizard-finish-btn"
                  type="button"
                  disabled={saving}
                  onClick={() => void handleSave()}
                  className="inline-flex min-h-9 items-center gap-1.5 rounded-full bg-[var(--emerald)] px-5 py-2 text-[length:var(--fs-sm)] font-semibold text-[#08150f] transition-transform hover:scale-[1.01] disabled:opacity-50"
                >
                  {saving ? <Loader2 className="h-4 w-4 animate-spin" /> : <Check className="h-4 w-4" />}
                  {saving ? "探活保存中…" : "完成配置并启动 ChaoBot"}
                </button>
              )}
            </>
          ) : (
            <>
              <span className="text-[length:var(--fs-xs)] text-[var(--on-surface-muted)]">
                仅连接 127.0.0.1 本机回环 · 凭据全程脱敏
              </span>
              <div className="flex flex-wrap items-center gap-2">
                <button
                  type="button"
                  onClick={closeSettings}
                  className="min-h-9 rounded-full border border-[var(--hairline-strong)] px-4 py-2 text-[length:var(--fs-sm)] text-[var(--on-surface)]/76 hover:bg-[var(--surface-high)]"
                >
                  取消
                </button>
                <button
                  id="save-settings-btn"
                  type="button"
                  disabled={saving}
                  onClick={() => void handleSave()}
                  className="inline-flex min-h-9 items-center gap-1.5 rounded-full bg-[var(--btn-primary-bg)] px-5 py-2 text-[length:var(--fs-sm)] font-semibold text-[var(--btn-primary-fg)] transition-all hover:bg-white disabled:opacity-50"
                >
                  {saving && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                  {saving ? "探活并应用…" : "保存并热生效"}
                </button>
              </div>
            </>
          )}
        </div>
      </div>
    </ModalDialog>
  );
}

function ProbeButton({
  id,
  loading,
  result,
  label,
  onClick,
}: {
  id: string;
  loading: boolean;
  result: ConnectivityTestResult | null;
  label: string;
  onClick: () => void;
}) {
  if (result?.ok) {
    return (
      <button
        id={id}
        type="button"
        onClick={onClick}
        className="tnum inline-flex min-h-8 shrink-0 items-center gap-1.5 rounded-full border border-[var(--emerald-border)] bg-[var(--emerald-bg)] px-3.5 py-1.5 text-[length:var(--fs-xs)] font-medium text-[var(--emerald)]"
      >
        <Check className="h-3.5 w-3.5 stroke-[2.5]" />
        <span>已连通 · {result.latencyMs} ms</span>
      </button>
    );
  }

  return (
    <button
      id={id}
      type="button"
      disabled={loading}
      onClick={onClick}
      className="inline-flex min-h-8 shrink-0 items-center gap-1.5 rounded-full border border-[var(--hairline-strong)] bg-[var(--surface-high)] px-3.5 py-1.5 text-[length:var(--fs-xs)] font-medium text-[var(--on-surface)] transition-colors hover:bg-[var(--surface-active)] disabled:opacity-55"
    >
      {loading && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
      {loading ? "检测中…" : label}
    </button>
  );
}

function InlineProbeAlert({ message, hint }: { message: string; hint?: string }) {
  return (
    <div className="error-card-surface rounded-[var(--r-md)] px-3.5 py-2.5 text-[length:var(--fs-xs)] text-[var(--coral)]">
      <p className="font-medium">{message}</p>
      {hint && <p className="mt-0.5 text-[var(--coral)]/80">{hint}</p>}
    </div>
  );
}

function Field({
  label,
  hint,
  error,
  children,
}: {
  label: string;
  hint?: string;
  error?: string;
  children: React.ReactNode;
}) {
  return (
    <label className="flex flex-col gap-1.5 text-[length:var(--fs-xs)] text-[var(--on-surface-variant)]">
      <span>{label}</span>
      {children}
      {error ? (
        <span className="text-[length:var(--fs-2xs)] text-[var(--coral)]">{error}</span>
      ) : hint ? (
        <span className="text-[length:var(--fs-2xs)] text-[var(--on-surface-muted)]">{hint}</span>
      ) : null}
    </label>
  );
}
