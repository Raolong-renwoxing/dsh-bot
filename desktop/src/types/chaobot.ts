export type WorkerKind = "dsh";
export interface DshOptions {
  provider?: string;
  model?: string;
  reasoningEffort?: string;
  permission?: string;
  agentTeams?: boolean;
}
export interface DshCatalog {
  models?: { id: string; name: string; models: {
    id: string; name: string; reasoning?: { efforts: { id: string; name: string }[] }
  }[] }[];
  permissions?: { value: string; name: string; description?: string }[];
}

export type TaskStatus =
  | "queued"
  | "running"
  | "waiting_input"
  | "waiting_approval"
  | "paused"
  | "completed"
  | "failed"
  | "cancelled";

export type SendResult =
  | { outcome: "accepted"; message?: string }
  | { outcome: "started"; task: WorkerTask; message?: string }
  | { outcome: "intercepted"; message: string }
  | { outcome: "rejected"; reason: string; status?: number }
  | { outcome: "unknown"; reason: string };

export type MainView = "chat" | "today" | "routines";

export type SettingsTab = "model" | "wecom" | "tools" | "safety";

export type ServiceState = "online" | "warning" | "error" | "checking";

export type HighRiskCategory =
  | "git_push"
  | "delete_branch_or_tag"
  | "delete_files"
  | "merge_branch_or_pr"
  | "destructive_git_reset";

export interface HealthServiceItem {
  id: "daemon" | "model" | "wecom" | "dsh";
  label: string;
  state: ServiceState;
  latencyMs?: number;
  detail: string;
  fixTab?: SettingsTab;
}

export interface HealthSnapshot {
  daemonOnline: boolean;
  mode: "live" | "demo";
  endpoint: string;
  uptimeSecs: number;
  services: HealthServiceItem[];
  updatedAt: string;
}

export interface DshWorkspaceInfo {
  id: string;
  name: string;
  path: string;
}

export interface DshSessionSummary {
  id: string;
  title: string;
  cwd?: string;
  updatedAt?: string;
  active: boolean;
  isSubagent: boolean;
  parentSessionId?: string;
  permissionPreset?: string;
  planMode?: boolean;
  planPending: boolean;
}

export interface DshTranscriptResponse {
  ok: boolean;
  sessionId: string;
  title?: string;
  cwd?: string;
  transcript?: string;
  messages?: { role: "user" | "assistant" | "system"; content: string }[];
  error?: string;
}

export interface DshBridgeStatus {
  connected: boolean;
  state: "connected" | "waiting" | "error";
  bridgeUrl: string;
  bridgePort: number;
  hasToken: boolean;
  clientId?: string;
  hostHome?: string;
  dshHomeDetected: boolean;
  pluginPathHint: string;
  workspaceCount: number;
  workspaces: DshWorkspaceInfo[];
  detail: string;
  lastError?: string;
}

export interface ToolScanItem {
  worker: WorkerKind;
  name: string;
  binPath: string;
  installed: boolean;
  loggedIn: boolean;
  version?: string;
  latencyMs?: number;
  hint?: string;
}

export interface MaskedConfig {
  isConfigured: boolean;
  model: {
    provider: string;
    baseUrl: string;
    modelName: string;
    hasApiKey: boolean;
    maskedApiKey: string;
  };
  wecom: {
    enabled: boolean;
    botId: string;
    hasSecret: boolean;
    maskedSecret: string;
    allowedUserId: string;
  };
  tools: {
    defaultWorker: WorkerKind;
    defaultRepoRoot: string;
    dshBridgePort: number;
    dshBridgeToken: string;
  };
  safety: {
    requireHighRiskApproval: boolean;
    isolateWorktreesByDefault: boolean;
    stallTimeoutSecs: number;
    turnTimeoutSecs: number;
    maxConcurrentTasks: number;
    highRiskActions: HighRiskCategory[];
  };
}

/**
 * Secrets are only carried transiently in-memory during submit
 * and NEVER written to localStorage, sessionStorage, or console logs.
 */
export interface ConfigUpdatePayload {
  model: {
    provider: string;
    baseUrl: string;
    modelName: string;
    apiKey?: string;
  };
  wecom: {
    enabled: boolean;
    botId: string;
    secret?: string;
    allowedUserId: string;
  };
  tools: {
    defaultWorker: WorkerKind;
    defaultRepoRoot: string;
    dshBridgePort: number;
    dshBridgeToken: string;
  };
  safety: {
    requireHighRiskApproval: boolean;
    isolateWorktreesByDefault: boolean;
    stallTimeoutSecs: number;
    turnTimeoutSecs: number;
    maxConcurrentTasks: number;
    highRiskActions: HighRiskCategory[];
  };
}

export interface ConnectivityTestResult {
  ok: boolean;
  latencyMs: number;
  message: string;
  fixHint?: string;
}

export interface ExecutionStep {
  id: string;
  tool: string;
  summary: string;
  durationMs: number;
  status: "done" | "running" | "error" | "blocked" | "unknown";
  output?: string;
}

export interface ApprovalRequest {
  execution?: "running" | "succeeded" | "failed" | "unknown";
  id: string;
  taskId: string;
  worker: WorkerKind;
  category: HighRiskCategory;
  actionLabel: string;
  targetPath: string;
  branchName?: string;
  commandPreview: string;
  impactSummary: string;
  status: "pending" | "approved" | "rejected";
  decidedAt?: string;
  note?: string;
  createdAt: string;
}

export interface InlineErrorCardData {
  id: string;
  title: string;
  reason: string;
  fixLabel: string;
  fixTab: SettingsTab;
}

export interface ChatMessage {
  id: string;
  sessionId: string; // "chaobot" or task id like "t-104"
  role: "user" | "assistant" | "system";
  source?: "desktop" | "wecom";
  content: string;
  thinking?: string;
  createdAt: string;
  streaming?: boolean;
  steps?: ExecutionStep[];
  dispatchTaskId?: string;
  approvalId?: string;
  errorCard?: InlineErrorCardData;
}

export interface WorkerTask {
  attemptId?: string;
  needsReview?: boolean;
  dshReceipt?: {
    requestId: string;
    sessionId: string;
    accepted: boolean;
    reconciling: boolean;
    proof?: {
      requestSeq: number;
      firstTurn: number;
      finalTurn: number;
      endSeq: number;
      toolResults: number;
    };
  };
  id: string;
  title: string;
  worker: WorkerKind;
  projectName: string;
  repoRoot: string;
  workingDir: string;
  worktreePath?: string;
  branchName?: string;
  nativeSessionId?: string;
  status: TaskStatus;
  archived: boolean;
  unread: boolean;
  lastPrompt: string;
  lastOutputPreview: string;
  diffSummary?: string;
  diffPatch?: string;
  diffDeferred?: boolean;
  terminalTail?: string[];
  outputFiles?: string[];
  errorMessage?: string;
  createdAt: string;
  updatedAt: string;
}

export interface RoutineItem {
  id: string;
  name: string;
  description: string;
  cron: string;
  cronLabel: string;
  worker: WorkerKind;
  repoRoot: string;
  enabled: boolean;
  running: boolean;
  lastStatus: "success" | "warning" | "idle";
  lastRunAt?: string;
  lastSummary: string;
  nextRunLabel: string;
}

export interface ActivityEvent {
  id: string;
  kind: "dispatch" | "approval" | "completed" | "routine" | "wecom" | "alert";
  title: string;
  detail: string;
  sessionId?: string;
  worker?: WorkerKind;
  timestamp: string;
}

export interface HistoryCursor {
  offset: number;
  beforeId: string;
}

export interface HistoryPage {
  messages: ChatMessage[];
  cursor: HistoryCursor | null;
}

export interface BootstrapResponse {
  historySessionId?: string;
  historyCursors?: Record<string, HistoryCursor>;
  deferredDiffIds?: string[];
  health: HealthSnapshot;
  config: MaskedConfig;
  toolScans: ToolScanItem[];
  dshBridge: DshBridgeStatus;
  tasks: WorkerTask[];
  messages: Record<string, ChatMessage[]>;
  approvals: Record<string, ApprovalRequest>;
  routines: RoutineItem[];
  activities: ActivityEvent[];
  daemonLogs: string[];
}

export type WsServerEvent =
  | { type: "history_window"; sessionId: string; page: HistoryPage }
  | ({ type: "execution_snapshot" } & Pick<BootstrapResponse, "tasks" | "historySessionId" | "historyCursors" | "deferredDiffIds" | "messages" | "approvals" | "activities" | "routines">)
  | { type: "health_update"; health: HealthSnapshot }
  | { type: "dsh_bridge_update"; dshBridge: DshBridgeStatus }
  | { type: "message_chunk"; sessionId: string; messageId: string; delta: string; done?: boolean }
  | { type: "message_added"; message: ChatMessage }
  | { type: "task_updated"; diffDeferred?: boolean; task: WorkerTask }
  | { type: "approval_requested"; approval: ApprovalRequest }
  | { type: "approval_resolved"; approval: ApprovalRequest }
  | { type: "activity_added"; activity: ActivityEvent }
  | { type: "routine_updated"; routine: RoutineItem }
  | { type: "alert"; title: string; message: string; sessionId?: string };
