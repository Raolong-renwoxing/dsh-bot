export type GroupPolicy = 'open' | 'allowlist' | 'disabled'
export type WeComRoutingMode = 'dedicated' | 'portal'
export type DshConnectionMode = 'managed' | 'external' | 'desktop-bridge'
export type DshConnectionState = 'disconnected' | 'starting' | 'connecting' | 'connected' | 'error'
export type ChannelConnectionState = 'connecting' | 'connected' | 'disconnected' | 'error'
export type PermissionPresetId = 'read-only' | 'workspace-write' | 'danger-full-access'

export interface DshStatusSnapshot {
  mode: DshConnectionMode
  state: DshConnectionState
  managedRunning: boolean
  managedPid?: number | null
  baseUrl?: string | null
  hostHome?: string | null
  clientId?: string | null
  mcpRegistered: boolean
  lastError?: string | null
  detail: string
  updatedAt: string
}

export interface DshConnectionConfig {
  mode: DshConnectionMode
  managedPort: number
  dshCommand: string
  externalUrl: string
  externalToken: string
  autoStartManaged: boolean
  autoRegisterMcp: boolean
  minimizeToTray: boolean
}

export interface McpStatusSnapshot {
  enabled: boolean
  running: boolean
  url: string
  port: number
  token: string
  registeredInDsh: boolean
}

export interface ChannelStatusSnapshot {
  id: string
  name: string
  enabled: boolean
  state: ChannelConnectionState
  maskedBotId: string
  hasSecret: boolean
  routingMode: WeComRoutingMode
  defaultBotId: string
  groupPolicy: GroupPolicy
  groupAllowFrom: string[]
  allowAllUsers: boolean
  allowedUserIds: string[]
  lastStatusAt: string
  lastTrafficAt?: string
  lastError?: string
  healthSummary: string
  disconnectedByOther: boolean
  reconnectAttempts: number
  autoReconnectPaused: boolean
  lastKnownChatId?: string
  directChatIds: string[]
  desktopChatId?: string | null
}

export interface BotProfile {
  id: string
  name: string
  role: string
  description: string
  avatar: { emoji: string; color: string; avatarId?: string }
  isMain: boolean
  /** The single connector this bot controls; absent = unbound. */
  connectorId?: string
  defaultModel?: { provider: string; model: string; reasoningEffort?: string }
  defaultCwd?: string
  permissionPreset: PermissionPresetId
  toolGroups: {
    control: boolean
    memory: boolean
    schedule: boolean
    collab: boolean
    files: boolean
  }
  memoryConsolidationEnabled: boolean
  consolidationCron?: string
  createdAt: string
  updatedAt: string
}

export interface MemoryEntryMeta {
  id: string
  scope: 'team' | 'bot' | 'chat'
  botId?: string
  chatKey?: string
  topic?: string
  title: string
  summary?: string
  tags: string[]
  updatedAt: string
  chars: number
  estimatedTokens: number
  filePath: string
}

export interface MemorySearchHit {
  entry: MemoryEntryMeta
  snippet: string
  score: number
}

export interface ScheduleWeComBinding {
  scheduleId: string
  botId: string
  channelId: string
  chatId: string
  chatType: 'single' | 'group'
  pushMode: 'summary' | 'full' | 'silent'
  lastPushAt?: string
  lastPushOk?: boolean
  lastPushError?: string
}

export interface MergedScheduleEntry {
  id: string
  title: string
  prompt: string
  kind: string
  status: string
  scheduledAt?: string
  ruleSummary: string
  targetSessionId?: string
  lastDelivery?: { deliveredAt?: string; targetSessionId?: string }
  binding?: ScheduleWeComBinding
}

export interface PolicyConfig {
  streamThrottleMs: number
  mergeTimeoutSecs: number
  approvalTimeoutSecs: number
  questionTimeoutSecs: number
  escapeCommandsEnabled: boolean
  maxBotHops: number
  memoryIndexMaxChars: number
  allowAllUsers: boolean
  allowedUserIds: Record<string, string[]>
  allowedWorkspaceRoots: string[]
}

export interface AuditEntry {
  ts: string
  level: 'info' | 'warn' | 'error'
  category: string
  actor: string
  summary: string
  detail?: { botId?: string; sessionId?: string; chatKey?: string; messageId?: string; guideId?: string }
}

export interface CatalogsView {
  models: Array<{ provider: string; model: string; name: string }>
  permissionPresets: Array<{ id: string; name: string; description?: string }>
  workspaces: Array<{ id?: string; name: string; path: string; source: string }>
}

export interface DesktopSession {
  botId: string
  sessionId: string
  title: string
  cwd: string | null
  permissionPreset: string | null
  planMode: boolean | null
  planPending: boolean
  running: boolean
  children: string[]
}

export type SessionAction =
  | { kind: 'new'; path: string; permission: PermissionPresetId; confirmed: true }
  | { kind: 'permission'; preset: PermissionPresetId; previous: string | null; confirmed: true }
  | { kind: 'plan'; enabled: boolean }
  | { kind: 'rename'; title: string }

export interface DshSkill {
  name: string
  description: string
  whenToUse?: string | null
}

export interface DesktopGuide {
  id: string
  botId: string
  question: string
  canBack: boolean
  multiSelect?: boolean
  selected?: number[]
  options: Array<[string, string]>
}

export interface AppOverview {
  desktopGuides: DesktopGuide[]
  desktopChatKeys: Record<string, string>
  pendingQuestions: Array<Omit<DesktopGuide, 'botId' | 'canBack'> & { chatKey: string }>
  desktopSessions: DesktopSession[]
  dsh: DshStatusSnapshot
  mcp: McpStatusSnapshot
  channels: ChannelStatusSnapshot[]
  botsCount: number
  schedulesCount: number
  activeSchedulesCount: number
  pendingApprovals: Array<{ id: string; chatKey: string; title: string; reason: string; createdAt: string }>
  pendingRouteConfirmations: Array<{ confirmId: string; botId: string; heading: string; guardOverride: boolean; reopenQuote?: boolean; canBack?: boolean }>
  pendingQuestionsCount: number
  runningSessions: Array<{ sessionId: string; title: string; cwd?: string | null; state: string; updatedAt?: string | null }>
  recentAudit: AuditEntry[]
  memoryCount: number
  dataDir: string
}

export interface WeComQrState {
  loginId: string
  status: 'pending' | 'scanned' | 'success' | 'expired' | 'error'
  qrUrl?: string
  qrDataUrl?: string
  botId?: string
  secret?: string
  message: string
  expiresAt: string
}

export interface TranslatorConfigView {
  enabled: boolean
  provider: string
  baseUrl: string
  model: string
  hasApiKey: boolean
  maskedApiKey: string
  timeoutMs: number
  polishOutput: boolean
  minConfidence: number
}

export interface TranslatorConfigInput {
  enabled: boolean
  provider: string
  baseUrl: string
  model: string
  /** Only sent when the user typed a new key; omitted means "keep the saved key". */
  apiKey?: string
  /** True when the user explicitly asked to remove the saved key. */
  clearApiKey?: boolean
  timeoutMs: number
  polishOutput: boolean
  minConfidence: number
}

export interface TranslatorTestResult {
  ok: boolean
  message: string
  latencyMs?: number
  model?: string
}

export interface DirectoryListingView {
  path: string
  parent?: string
  entries: Array<{ name: string; path: string }>
}
