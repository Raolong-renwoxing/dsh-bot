import { useEffect, useState } from "react";
import {
  AlertTriangle,
  ArrowLeft,
  ArrowRight,
  Bot,
  Check,
  Eye,
  EyeOff,
  Loader2,
  MessageCircle,
  RefreshCw,
  RotateCw,
  ShieldCheck,
  Terminal,
  Wrench,
  X,
} from "lucide-react";
import { BotAvatar } from "@/components/ui/BotAvatar";
import { StatusDot } from "@/components/ui/StatusDot";
import { Switch } from "@/components/ui/Switch";
import { cn } from "@/lib/utils";
import { useChaoBot } from "@/store/useChaoBotStore";
import type {
  ConfigUpdatePayload,
  ConnectivityTestResult,
  HighRiskCategory,
  SettingsTab,
  WorkerKind,
} from "@/types/chaobot";

const SETTINGS_TABS: { id: SettingsTab; label: string; stepIndex: number; icon: typeof Bot }[] = [
  { id: "model", label: "大模型", stepIndex: 0, icon: Bot },
  { id: "wecom", label: "企业微信", stepIndex: 1, icon: MessageCircle },
  { id: "tools", label: "本机工具", stepIndex: 2, icon: Wrench },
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
    toolScans,
    daemonLogs,
    testModel,
    testWeCom,
    rescanTools,
    saveConfig,
    restartDaemon,
  } = useChaoBot();

  // Form state — secrets are strictly transient in memory and cleared on close
  const [provider, setProvider] = useState(config.model.provider);
  const [baseUrl, setBaseUrl] = useState(config.model.baseUrl);
  const [modelName, setModelName] = useState(config.model.modelName);
  const [apiKeyInput, setApiKeyInput] = useState("");
  const [showApiKey, setShowApiKey] = useState(false);

  const [wecomEnabled, setWecomEnabled] = useState(config.wecom.enabled);
  const [corpId, setCorpId] = useState(config.wecom.corpId);
  const [agentId, setAgentId] = useState(config.wecom.agentId);
  const [botId, setBotId] = useState(config.wecom.botId);
  const [wecomSecretInput, setWecomSecretInput] = useState("");
  const [showWecomSecret, setShowWecomSecret] = useState(false);
  const [allowedUserId, setAllowedUserId] = useState(config.wecom.allowedUserId);

  const [defaultWorker, setDefaultWorker] = useState<WorkerKind>(config.tools.defaultWorker);
  const [defaultRepoRoot, setDefaultRepoRoot] = useState(config.tools.defaultRepoRoot);
  const [claudeBin, setClaudeBin] = useState(config.tools.claudeBin);
  const [codexBin, setCodexBin] = useState(config.tools.codexBin);
  const [dshBin, setDshBin] = useState(config.tools.dshBin);
  const [dshPort, setDshPort] = useState(config.tools.dshPort);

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
    setCorpId(config.wecom.corpId);
    setAgentId(config.wecom.agentId);
    setBotId(config.wecom.botId);
    setWecomSecretInput("");
    setShowWecomSecret(false);
    setAllowedUserId(config.wecom.allowedUserId);

    setDefaultWorker(config.tools.defaultWorker);
    setDefaultRepoRoot(config.tools.defaultRepoRoot);
    setClaudeBin(config.tools.claudeBin);
    setCodexBin(config.tools.codexBin);
    setDshBin(config.tools.dshBin);
    setDshPort(config.tools.dshPort);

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

  if (!settingsOpen) return null;

  const currentStepIdx = SETTINGS_TABS.findIndex((t) => t.id === settingsTab);
  const progressPct = ((currentStepIdx + 1) / SETTINGS_TABS.length) * 100;

  const validateField = (name: string, value: string) => {
    let err = "";
    if (name === "baseUrl") {
      if (!value.trim()) err = "请填写模型接口地址，例如 https://api.deepseek.com/v1";
      else if (!/^https?:\/\//i.test(value.trim())) err = "接口地址需以 http:// 或 https:// 开头";
    } else if (name === "modelName" && !value.trim()) {
      err = "请填写默认模型名称";
    } else if (name === "corpId" && wecomEnabled && !value.trim()) {
      err = "启用企业微信时需填写 CorpID";
    } else if (name === "allowedUserId" && wecomEnabled && !value.trim()) {
      err = "必须配置本人企微账号白名单，防止他人误控本机";
    }
    setFieldErrors((prev) => ({ ...prev, [name]: err }));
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
    const res = await testWeCom({
      corpId,
      agentId,
      botId,
      secret: wecomSecretInput.trim() || undefined,
      allowedUserId,
    });
    setWecomTestResult(res);
    setTestingWecom(false);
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
        corpId: corpId.trim(),
        agentId: agentId.trim(),
        botId: botId.trim(),
        secret: wecomSecretInput.trim() || undefined,
        allowedUserId: allowedUserId.trim(),
      },
      tools: {
        defaultWorker,
        defaultRepoRoot: defaultRepoRoot.trim(),
        claudeBin: claudeBin.trim() || "claude",
        codexBin: codexBin.trim() || "codex",
        dshBin: dshBin.trim() || "dsh",
        dshPort: Number(dshPort) || 39180,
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
      // Clear transient secret inputs from memory immediately
      setApiKeyInput("");
      setWecomSecretInput("");
      if (wizardMode) {
        window.setTimeout(() => closeSettings(), 550);
      }
    }
  };

  return (
    <div
      className="animate-backdrop-enter fixed inset-0 z-50 flex items-center justify-center bg-black/62 p-4 backdrop-blur-[8px]"
      role="dialog"
      aria-modal="true"
      aria-labelledby="settings-modal-title"
      onClick={(e) => {
        if (e.target === e.currentTarget) closeSettings();
      }}
    >
      <div className="glass-modal animate-modal-enter relative flex max-h-[88vh] w-full max-w-[720px] flex-col overflow-hidden rounded-[24px]">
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
        <div className="flex items-center justify-between gap-4 border-b border-[var(--hairline)] px-6 py-4">
          <div>
            <h2 id="settings-modal-title" className="text-[17px] font-medium text-[var(--on-surface)]">
              {wizardMode
                ? `欢迎使用 ChaoBot · 4 步开箱向导 (${currentStepIdx + 1}/4)`
                : "ChaoBot 设置"}
            </h2>
            <p className="mt-0.5 text-[12.5px] text-[var(--on-surface-variant)]">
              {wizardMode
                ? "无需命令行即可跑通模型、企业微信与本机工具，所有密钥仅交由本地后端安全保存。"
                : "修改保存时自动执行探活校验，异常将自动回滚至上一可用版本。"}
            </p>
          </div>
          <button
            id="close-settings-btn"
            type="button"
            onClick={closeSettings}
            aria-label="关闭设置浮层"
            className="flex h-8 w-8 items-center justify-center rounded-full border border-[var(--hairline)] bg-[var(--surface-dim)] text-[var(--on-surface-variant)] transition-colors hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)]"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Top 4-Tab Segmented Bar */}
        <div className="border-b border-[var(--hairline)] px-6 py-3">
          <div className="grid grid-cols-4 gap-1.5 rounded-[16px] border border-[var(--hairline)] bg-[var(--surface-card)] p-1">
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
                    "flex items-center justify-center gap-1.5 rounded-[12px] px-3 py-2 text-[13px] font-medium transition-all",
                    active
                      ? "bg-[var(--surface-active)] text-[var(--on-surface)] shadow-[inset_0_1px_0_rgba(255,255,255,0.12)]"
                      : "text-[var(--on-surface-variant)] hover:bg-[var(--surface-dim)] hover:text-[var(--on-surface)]/90"
                  )}
                >
                  <Icon className="h-3.5 w-3.5" />
                  <span>{tab.label}</span>
                </button>
              );
            })}
          </div>
        </div>

        {/* Scrollable Body */}
        <div className="flex-1 overflow-y-auto px-6 py-5">
          {/* TAB 1: 大模型 */}
          {settingsTab === "model" && (
            <div className="flex flex-col gap-4">
              <div className="flex items-center justify-between rounded-[16px] border border-[var(--hairline)] bg-[var(--surface-card)] px-4 py-3">
                <div>
                  <p className="text-[13.5px] font-medium text-[var(--on-surface)]">主控模型连通性</p>
                  <p className="text-[12px] text-[var(--on-surface-variant)]">
                    负责理解你的中文指令、拆解任务并调度本机三大工程工具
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
                    className="w-full rounded-[12px] border border-[var(--hairline)] bg-[var(--surface-elevated)] px-3 py-2.5 text-[13.5px] text-[var(--on-surface)] focus:border-[var(--accent)]/60 focus:outline-none"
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
                    className="w-full rounded-[12px] border border-[var(--hairline)] bg-[var(--surface-input)] px-3 py-2.5 font-mono text-[13px] text-[var(--on-surface)] placeholder:text-[var(--on-surface-muted)] focus:border-[var(--accent)]/60 focus:outline-none"
                  />
                </Field>
              </div>

              <Field label="API 接口地址 (Base URL)" error={fieldErrors.baseUrl}>
                <input
                  value={baseUrl}
                  onChange={(e) => setBaseUrl(e.target.value)}
                  onBlur={() => validateField("baseUrl", baseUrl)}
                  placeholder="https://api.deepseek.com/v1"
                  className="w-full rounded-[12px] border border-[var(--hairline)] bg-[var(--surface-input)] px-3 py-2.5 font-mono text-[13px] text-[var(--on-surface)] placeholder:text-[var(--on-surface-muted)] focus:border-[var(--accent)]/60 focus:outline-none"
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
                    className="w-full rounded-[12px] border border-[var(--hairline)] bg-[var(--surface-input)] py-2.5 pr-10 pl-3 font-mono text-[13px] text-[var(--on-surface)] placeholder:text-[var(--on-surface-muted)] focus:border-[var(--accent)]/60 focus:outline-none"
                  />
                  <button
                    type="button"
                    onClick={() => setShowApiKey((v) => !v)}
                    aria-label={showApiKey ? "隐藏输入" : "显示新输入"}
                    className="absolute top-1/2 right-2.5 -translate-y-1/2 rounded-md p-1 text-[var(--on-surface-muted)] hover:text-[var(--on-surface)]"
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
              <div className="flex items-center justify-between rounded-[16px] border border-[var(--hairline)] bg-[var(--surface-card)] px-4 py-3">
                <div className="flex items-center gap-3">
                  <Switch checked={wecomEnabled} onCheckedChange={setWecomEnabled} ariaLabel="启用企业微信长连接" />
                  <div>
                    <p className="text-[13.5px] font-medium text-[var(--on-surface)]">企业微信智能机器人长连接</p>
                    <p className="text-[12px] text-[var(--on-surface-variant)]">
                      免公网 IP，仅限本人私聊控制并支持手机端一键审批
                    </p>
                  </div>
                </div>
                <ProbeButton
                  id="test-wecom-btn"
                  loading={testingWecom}
                  result={wecomTestResult}
                  label="发测试消息"
                  onClick={() => void handleTestWeCom()}
                />
              </div>

              {wecomTestResult && !wecomTestResult.ok && (
                <InlineProbeAlert message={wecomTestResult.message} />
              )}

              <div className="grid grid-cols-1 gap-3.5 sm:grid-cols-2">
                <Field label="企业 ID (CorpID)" error={fieldErrors.corpId}>
                  <input
                    value={corpId}
                    onChange={(e) => setCorpId(e.target.value)}
                    onBlur={() => validateField("corpId", corpId)}
                    placeholder="ww..."
                    className="w-full rounded-[12px] border border-[var(--hairline)] bg-[var(--surface-input)] px-3 py-2.5 font-mono text-[13px] text-[var(--on-surface)] focus:border-[var(--accent)]/60 focus:outline-none"
                  />
                </Field>
                <Field label="应用 AgentId">
                  <input
                    value={agentId}
                    onChange={(e) => setAgentId(e.target.value)}
                    placeholder="1000018"
                    className="w-full rounded-[12px] border border-[var(--hairline)] bg-[var(--surface-input)] px-3 py-2.5 font-mono text-[13px] text-[var(--on-surface)] focus:border-[var(--accent)]/60 focus:outline-none"
                  />
                </Field>
              </div>

              <div className="grid grid-cols-1 gap-3.5 sm:grid-cols-2">
                <Field label="智能机器人 BotID">
                  <input
                    value={botId}
                    onChange={(e) => setBotId(e.target.value)}
                    placeholder="chaobot_ws_prod"
                    className="w-full rounded-[12px] border border-[var(--hairline)] bg-[var(--surface-input)] px-3 py-2.5 font-mono text-[13px] text-[var(--on-surface)] focus:border-[var(--accent)]/60 focus:outline-none"
                  />
                </Field>
                <Field label="本人企微账号白名单 (UserID)" error={fieldErrors.allowedUserId}>
                  <input
                    value={allowedUserId}
                    onChange={(e) => setAllowedUserId(e.target.value)}
                    onBlur={() => validateField("allowedUserId", allowedUserId)}
                    placeholder="你的企业微信 UserID"
                    className="w-full rounded-[12px] border border-[var(--hairline)] bg-[var(--surface-input)] px-3 py-2.5 font-mono text-[13px] text-[var(--on-surface)] focus:border-[var(--accent)]/60 focus:outline-none"
                  />
                </Field>
              </div>

              <Field
                label="企业微信 Secret（圆点掩码保护，留空保留原值）"
                hint={config.wecom.hasSecret ? "当前 Secret 已安全托管于系统凭据库" : undefined}
              >
                <div className="relative">
                  <input
                    type={showWecomSecret ? "text" : "password"}
                    autoComplete="off"
                    value={wecomSecretInput}
                    onChange={(e) => setWecomSecretInput(e.target.value)}
                    placeholder={
                      config.wecom.hasSecret ? "••••••••••••••••••••（留空保留原值）" : "粘贴企微应用 Secret"
                    }
                    className="w-full rounded-[12px] border border-[var(--hairline)] bg-[var(--surface-input)] py-2.5 pr-10 pl-3 font-mono text-[13px] text-[var(--on-surface)] placeholder:text-[var(--on-surface-muted)] focus:border-[var(--accent)]/60 focus:outline-none"
                  />
                  <button
                    type="button"
                    onClick={() => setShowWecomSecret((v) => !v)}
                    aria-label={showWecomSecret ? "隐藏输入" : "显示新输入"}
                    className="absolute top-1/2 right-2.5 -translate-y-1/2 rounded-md p-1 text-[var(--on-surface-muted)] hover:text-[var(--on-surface)]"
                  >
                    {showWecomSecret ? <EyeOff className="h-4 w-4" /> : <Eye className="h-4 w-4" />}
                  </button>
                </div>
              </Field>
            </div>
          )}

          {/* TAB 3: 本机工具 */}
          {settingsTab === "tools" && (
            <div className="flex flex-col gap-4">
              <div className="flex items-center justify-between">
                <div>
                  <p className="text-[13.5px] font-medium text-[var(--on-surface)]">本机编码 CLI 扫描状态</p>
                  <p className="text-[12px] text-[var(--on-surface-variant)]">
                    自动探测 Claude Code、Codex 与 DSH 的安装路径、版本与登录授权状态
                  </p>
                </div>
                <button
                  id="rescan-tools-btn"
                  type="button"
                  disabled={scanningTools}
                  onClick={() => void handleRescanTools()}
                  className="inline-flex items-center gap-1.5 rounded-full border border-[var(--hairline-strong)] bg-[var(--surface-high)] px-3.5 py-1.5 text-[12.5px] font-medium text-[var(--on-surface)] transition-colors hover:bg-[var(--surface-active)] disabled:opacity-50"
                >
                  <RefreshCw className={cn("h-3.5 w-3.5", scanningTools && "animate-spin")} />
                  {scanningTools ? "正在扫描…" : "一键重检"}
                </button>
              </div>

              <div className="flex flex-col gap-2.5">
                {toolScans.map((tool) => {
                  const needsLogin = tool.installed && !tool.loggedIn;
                  return (
                    <div
                      key={tool.worker}
                      className={cn(
                        "rounded-[16px] border p-3.5",
                        needsLogin
                          ? "border-[var(--amber-border)] bg-[var(--amber-bg)]"
                          : "border-[var(--hairline)] bg-[var(--surface-card)]"
                      )}
                    >
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <div className="flex items-center gap-3">
                          <BotAvatar kind={tool.worker} size="sm" />
                          <div>
                            <div className="flex items-center gap-2">
                              <span className="text-[14px] font-medium text-[var(--on-surface)]">{tool.name}</span>
                              {tool.version && (
                                <span className="font-mono text-[11.5px] text-[var(--on-surface-muted)]">
                                  {tool.version}
                                </span>
                              )}
                            </div>
                            <p className="mt-0.5 font-mono text-[11.5px] text-[var(--on-surface-muted)]">
                              {tool.binPath}
                            </p>
                          </div>
                        </div>

                        <div className="flex items-center gap-2">
                          {tool.latencyMs !== undefined && (
                            <span className="tnum font-mono text-[11.5px] text-[var(--on-surface-muted)]">
                              {tool.latencyMs} ms
                            </span>
                          )}
                          <span
                            className={cn(
                              "inline-flex items-center gap-1.5 rounded-full px-2.5 py-1 text-[12px] font-medium",
                              needsLogin
                                ? "bg-[var(--amber-bg)] text-[var(--amber)]"
                                : "bg-[var(--emerald-bg)] text-[var(--emerald)]"
                            )}
                          >
                            <StatusDot variant={needsLogin ? "warning" : "online"} />
                            {needsLogin ? "未登录" : "已就绪"}
                          </span>
                        </div>
                      </div>

                      {tool.hint && (
                        <div className="mt-2.5 flex items-center justify-between gap-3 rounded-[12px] bg-black/25 px-3 py-2 text-[12.5px] text-[var(--amber)]">
                          <span className="inline-flex items-center gap-2">
                            <AlertTriangle className="h-3.5 w-3.5 shrink-0 text-[var(--amber)]" />
                            {tool.hint}
                          </span>
                          <button
                            type="button"
                            onClick={() => void handleRescanTools()}
                            className="shrink-0 rounded-full bg-[#fbbf24]/20 px-2.5 py-0.5 text-[11.5px] font-medium text-[var(--amber)] hover:opacity-92/30"
                          >
                            已完成，重检
                          </button>
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>

              <div className="grid grid-cols-1 gap-3.5 sm:grid-cols-2">
                <Field label="未指定时的默认 Worker">
                  <select
                    value={defaultWorker}
                    onChange={(e) => setDefaultWorker(e.target.value as WorkerKind)}
                    className="w-full rounded-[12px] border border-[var(--hairline)] bg-[var(--surface-elevated)] px-3 py-2.5 text-[13.5px] text-[var(--on-surface)] focus:border-[var(--accent)]/60 focus:outline-none"
                  >
                    <option value="claude">Claude Code</option>
                    <option value="codex">Codex</option>
                    <option value="dsh">DSH (DeepSeek Harness)</option>
                  </select>
                </Field>
                <Field label="默认代码仓库根目录">
                  <input
                    value={defaultRepoRoot}
                    onChange={(e) => setDefaultRepoRoot(e.target.value)}
                    className="w-full rounded-[12px] border border-[var(--hairline)] bg-[var(--surface-input)] px-3 py-2.5 font-mono text-[12.5px] text-[var(--on-surface)] focus:border-[var(--accent)]/60 focus:outline-none"
                  />
                </Field>
              </div>

              <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
                <Field label="Claude 命令">
                  <input
                    value={claudeBin}
                    onChange={(e) => setClaudeBin(e.target.value)}
                    className="w-full rounded-[10px] border border-[var(--hairline)] bg-[var(--surface-input)] px-2.5 py-2 font-mono text-[12.5px] text-[var(--on-surface)]"
                  />
                </Field>
                <Field label="Codex 命令">
                  <input
                    value={codexBin}
                    onChange={(e) => setCodexBin(e.target.value)}
                    className="w-full rounded-[10px] border border-[var(--hairline)] bg-[var(--surface-input)] px-2.5 py-2 font-mono text-[12.5px] text-[var(--on-surface)]"
                  />
                </Field>
                <Field label="DSH 命令">
                  <input
                    value={dshBin}
                    onChange={(e) => setDshBin(e.target.value)}
                    className="w-full rounded-[10px] border border-[var(--hairline)] bg-[var(--surface-input)] px-2.5 py-2 font-mono text-[12.5px] text-[var(--on-surface)]"
                  />
                </Field>
                <Field label="DSH 托管端口">
                  <input
                    type="number"
                    value={dshPort}
                    onChange={(e) => setDshPort(Number(e.target.value))}
                    className="tnum w-full rounded-[10px] border border-[var(--hairline)] bg-[var(--surface-input)] px-2.5 py-2 font-mono text-[12.5px] text-[var(--on-surface)]"
                  />
                </Field>
              </div>

              {/* Daemon Service Control & Log Tail */}
              <div className="rounded-[16px] border border-[var(--hairline)] bg-[var(--surface-card)] p-3.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="inline-flex items-center gap-2 text-[13px] font-medium text-[var(--on-surface)]/88">
                    <Terminal className="h-3.5 w-3.5 text-[var(--accent)]" />
                    ZeroClaw 本地守护进程控制
                  </span>
                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      onClick={() => setShowLogs((v) => !v)}
                      className="rounded-full border border-[var(--hairline)] px-3 py-1 text-[12px] text-[var(--on-surface-variant)] hover:bg-[var(--surface-high)]"
                    >
                      {showLogs ? "隐藏日志" : "查看最近日志"}
                    </button>
                    <button
                      type="button"
                      onClick={() => void restartDaemon()}
                      className="inline-flex items-center gap-1 rounded-full border border-[var(--hairline)] bg-[var(--surface-dim)] px-3 py-1 text-[12px] text-[var(--on-surface)]/88 hover:bg-[var(--surface-active)]"
                    >
                      <RotateCw className="h-3 w-3" />
                      重启服务
                    </button>
                  </div>
                </div>
                {showLogs && (
                  <pre className="mt-3 max-h-36 overflow-y-auto rounded-[12px] border border-[var(--hairline)] bg-[var(--surface-code)] p-3 font-mono text-[11.5px] leading-[1.6] text-[var(--on-surface-variant)]">
                    {daemonLogs.join("\n")}
                  </pre>
                )}
              </div>
            </div>
          )}

          {/* TAB 4: 安全审批 */}
          {settingsTab === "safety" && (
            <div className="flex flex-col gap-4">
              <div className="flex items-center justify-between rounded-[16px] border border-[var(--amber-border)] bg-[var(--amber-bg)] px-4 py-3.5">
                <div>
                  <p className="text-[14px] font-medium text-[var(--on-surface)]">高风险操作强制二次审批</p>
                  <p className="mt-0.5 text-[12.5px] text-[var(--on-surface-variant)]">
                    常规编码、读代码、跑测试自动执行；触发下方高风险动作必须经你确认放行
                  </p>
                </div>
                <Switch
                  checked={requireHighRiskApproval}
                  onCheckedChange={setRequireHighRiskApproval}
                  ariaLabel="启用高风险操作强制审批"
                />
              </div>

              <div className="flex items-center justify-between rounded-[16px] border border-[var(--hairline)] bg-[var(--surface-card)] px-4 py-3">
                <div>
                  <p className="text-[13.5px] font-medium text-[var(--on-surface)]">并发任务默认启用 Git Worktree 隔离</p>
                  <p className="mt-0.5 text-[12px] text-[var(--on-surface-variant)]">
                    为每个写代码任务自动创建独立分支目录，避免多 Worker 互相覆盖改动
                  </p>
                </div>
                <Switch
                  checked={isolateWorktrees}
                  onCheckedChange={setIsolateWorktrees}
                  ariaLabel="启用 worktree 隔离"
                />
              </div>

              <div>
                <p className="mb-2 text-[13px] font-medium text-[var(--on-surface)]/82">拦截动作清单</p>
                <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                  {HIGH_RISK_OPTIONS.map((opt) => {
                    const checked = highRiskActions.includes(opt.id);
                    return (
                      <button
                        key={opt.id}
                        type="button"
                        onClick={() => toggleRiskCategory(opt.id)}
                        className={cn(
                          "flex items-start gap-2.5 rounded-[14px] border p-3 text-left transition-colors",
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
                        <div>
                          <p className="text-[13px] font-medium text-[var(--on-surface)]">{opt.label}</p>
                          <p className="text-[11.5px] text-[var(--on-surface-muted)]">{opt.desc}</p>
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
                    className="tnum w-full rounded-[12px] border border-[var(--hairline)] bg-[var(--surface-input)] px-3 py-2 font-mono text-[13px] text-[var(--on-surface)]"
                  />
                </Field>
                <Field label="单轮超时上限 (秒, 0不限)">
                  <input
                    type="number"
                    min={0}
                    value={turnTimeoutSecs}
                    onChange={(e) => setTurnTimeoutSecs(Number(e.target.value))}
                    className="tnum w-full rounded-[12px] border border-[var(--hairline)] bg-[var(--surface-input)] px-3 py-2 font-mono text-[13px] text-[var(--on-surface)]"
                  />
                </Field>
                <Field label="最大并发 Worker 上限">
                  <input
                    type="number"
                    min={1}
                    max={8}
                    value={maxConcurrentTasks}
                    onChange={(e) => setMaxConcurrentTasks(Number(e.target.value))}
                    className="tnum w-full rounded-[12px] border border-[var(--hairline)] bg-[var(--surface-input)] px-3 py-2 font-mono text-[13px] text-[var(--on-surface)]"
                  />
                </Field>
              </div>
            </div>
          )}

          {/* Atomic Save Feedback */}
          {saveFeedback && (
            <div
              className={cn(
                "mt-4 rounded-[14px] border px-3.5 py-2.5 text-[13px]",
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
        <div className="flex items-center justify-between gap-3 border-t border-[var(--hairline)] px-6 py-4">
          {wizardMode ? (
            <>
              <button
                type="button"
                disabled={currentStepIdx === 0}
                onClick={() => setSettingsTab(SETTINGS_TABS[Math.max(0, currentStepIdx - 1)].id)}
                className="inline-flex items-center gap-1.5 rounded-full border border-[var(--hairline-strong)] px-4 py-2 text-[13px] text-[var(--on-surface)]/82 transition-colors hover:bg-[var(--surface-high)] disabled:opacity-35"
              >
                <ArrowLeft className="h-3.5 w-3.5" />
                上一步
              </button>

              {currentStepIdx < SETTINGS_TABS.length - 1 ? (
                <button
                  id="wizard-next-btn"
                  type="button"
                  onClick={() => setSettingsTab(SETTINGS_TABS[currentStepIdx + 1].id)}
                  className="inline-flex items-center gap-1.5 rounded-full bg-[var(--btn-primary-bg)] px-5 py-2 text-[13.5px] font-medium text-[var(--btn-primary-fg)] transition-transform hover:scale-[1.01]"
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
                  className="inline-flex items-center gap-1.5 rounded-full bg-[var(--emerald)] px-5 py-2 text-[13.5px] font-semibold text-[#08150f] transition-transform hover:scale-[1.01] disabled:opacity-50"
                >
                  {saving ? <Loader2 className="h-4 w-4 animate-spin" /> : <Check className="h-4 w-4" />}
                  {saving ? "探活保存中…" : "完成配置并启动 ChaoBot"}
                </button>
              )}
            </>
          ) : (
            <>
              <span className="text-[12px] text-[var(--on-surface-muted)]">
                仅连接 127.0.0.1 本机回环 · 凭据全程脱敏
              </span>
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  onClick={closeSettings}
                  className="rounded-full border border-[var(--hairline-strong)] px-4 py-2 text-[13px] text-[var(--on-surface)]/76 hover:bg-[var(--surface-high)]"
                >
                  取消
                </button>
                <button
                  id="save-settings-btn"
                  type="button"
                  disabled={saving}
                  onClick={() => void handleSave()}
                  className="inline-flex items-center gap-1.5 rounded-full bg-[var(--btn-primary-bg)] px-5 py-2 text-[13px] font-semibold text-[var(--btn-primary-fg)] transition-all hover:bg-white disabled:opacity-50"
                >
                  {saving && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                  {saving ? "探活并应用…" : "保存并热生效"}
                </button>
              </div>
            </>
          )}
        </div>
      </div>
    </div>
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
        className="tnum inline-flex shrink-0 items-center gap-1.5 rounded-full border border-[var(--emerald-border)] bg-[var(--emerald-bg)] px-3.5 py-1.5 text-[12.5px] font-medium text-[var(--emerald)]"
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
      className="inline-flex shrink-0 items-center gap-1.5 rounded-full border border-[var(--hairline-strong)] bg-[var(--surface-high)] px-3.5 py-1.5 text-[12.5px] font-medium text-[var(--on-surface)] transition-colors hover:bg-[var(--surface-active)] disabled:opacity-55"
    >
      {loading && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
      {loading ? "检测中…" : label}
    </button>
  );
}

function InlineProbeAlert({ message, hint }: { message: string; hint?: string }) {
  return (
    <div className="error-card-surface rounded-[14px] px-3.5 py-2.5 text-[12.5px] text-[var(--coral)]">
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
    <label className="flex flex-col gap-1.5 text-[12.5px] text-[var(--on-surface-variant)]">
      <span>{label}</span>
      {children}
      {error ? (
        <span className="text-[11.5px] text-[var(--coral)]">{error}</span>
      ) : hint ? (
        <span className="text-[11.5px] text-[var(--on-surface-muted)]">{hint}</span>
      ) : null}
    </label>
  );
}
