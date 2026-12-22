import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { open } from '@tauri-apps/plugin-dialog'

import type {
  AppOverview,
  AuditEntry,
  BotProfile,
  CatalogsView,
  ChannelStatusSnapshot,
  DirectoryListingView,
  DesktopSession,
  DshSkill,
  SessionAction,
  DshConnectionConfig,
  DshStatusSnapshot,
  McpStatusSnapshot,
  MemoryEntryMeta,
  MemorySearchHit,
  MergedScheduleEntry,
  PolicyConfig,
  TranslatorConfigInput,
  TranslatorConfigView,
  TranslatorTestResult,
  WeComQrState,
} from './types'

export const isTauri = () =>
  typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window

export const api = {
  startWindowDrag: () => invoke<void>('start_window_drag'),
  getOverview: () => invoke<AppOverview>('get_overview'),
  desktopSessions: () => invoke<DesktopSession[]>('desktop_sessions'),
  desktopSkills: (botId: string, sessionId: string) =>
    invoke<DshSkill[]>('desktop_skills', { botId, sessionId }),
  sessionAction: (botId: string, sessionId: string | null, action: SessionAction) =>
    invoke<void>('desktop_session_action', { botId, sessionId, action }),
  sendDesktopMessage: (botId: string, text: string, chatKey: string, messageId: string, guideId?: string) =>
    invoke<void>('send_desktop_message', { botId, text, chatKey, messageId, guideId: guideId ?? null }),
  cancelDesktopMessage: (botId: string) => invoke<boolean>('cancel_desktop_message', { botId }),
  resolveRouteConfirmation: (confirmId: string, approve: boolean) =>
    invoke<string>('resolve_route_confirmation', { confirmId, approve }),

  getDshStatus: () => invoke<DshStatusSnapshot>('get_dsh_status'),
  getDshConfig: () => invoke<DshConnectionConfig>('get_dsh_config'),
  updateDshConfig: (config: DshConnectionConfig) =>
    invoke<DshStatusSnapshot>('update_dsh_config', { config }),
  connectDsh: (url: string, token?: string) =>
    invoke<DshStatusSnapshot>('connect_dsh', { url, token: token || null }),
  disconnectDsh: () => invoke<DshStatusSnapshot>('disconnect_dsh'),
  startManagedDsh: () => invoke<DshStatusSnapshot>('start_managed_dsh'),
  stopManagedDsh: () => invoke<DshStatusSnapshot>('stop_managed_dsh'),
  registerMcpInDsh: () => invoke<string>('register_mcp_in_dsh'),
  getDshLogs: () => invoke<string[]>('get_dsh_logs'),
  getMcpStatus: () => invoke<McpStatusSnapshot>('get_mcp_status'),

  listChannels: () => invoke<ChannelStatusSnapshot[]>('list_channels'),
  upsertChannel: (input: Record<string, unknown>) =>
    invoke<{ ok: boolean; channel: { id: string; name: string; maskedBotId: string; hasSecret: boolean } }>(
      'upsert_channel',
      { input },
    ),
  deleteChannel: (id: string) => invoke<{ ok: boolean }>('delete_channel', { id }),
  reconnectChannel: (id: string) =>
    invoke<{ ok: boolean; message: string }>('reconnect_channel', { id }),
  testSendChannel: (id: string) =>
    invoke<{ ok: boolean; chatId?: string; message: string }>('test_send_channel', { id }),
  startWeComQr: () => invoke<WeComQrState>('start_wecom_qr'),
  pollWeComQr: (loginId: string) => invoke<WeComQrState>('poll_wecom_qr', { loginId }),
  importLegacyChannels: () => invoke<number>('import_legacy_channels'),

  listBots: () => invoke<BotProfile[]>('list_bots'),
  saveBot: (input: Record<string, unknown>) => invoke<BotProfile>('save_bot', { input }),
  deleteBot: (id: string) => invoke<{ ok: boolean }>('delete_bot', { id }),
  readBotSoul: (id: string) =>
    invoke<{ id: string; content: string; path: string }>('read_bot_soul', { id }),
  writeBotSoul: (id: string, content: string) =>
    invoke<{ ok: boolean }>('write_bot_soul', { id, content }),

  listMemories: () => invoke<MemoryEntryMeta[]>('list_memories'),
  readMemory: (addr: { scope: string; botId?: string; chatKey?: string; topic?: string }) =>
    invoke<{ exists: boolean; raw: string; body: string; meta?: MemoryEntryMeta }>('read_memory', { addr }),
  writeMemory: (input: {
    scope: 'team' | 'bot' | 'chat'
    botId?: string
    chatKey?: string
    topic?: string
    content: string
    summary?: string
    tags?: string[]
    rawMode?: boolean
  }) => invoke<{ ok: boolean; meta: MemoryEntryMeta }>('write_memory', { input }),
  deleteMemory: (addr: { scope: string; botId?: string; chatKey?: string; topic?: string }) =>
    invoke<{ ok: boolean }>('delete_memory', { addr }),
  searchMemories: (query: string) => invoke<MemorySearchHit[]>('search_memories', { query }),

  listSchedules: () => invoke<MergedScheduleEntry[]>('list_schedules'),
  createSchedule: (input: Record<string, unknown>) =>
    invoke<MergedScheduleEntry>('create_schedule', { input }),
  editSchedule: (input: Record<string, unknown>) =>
    invoke<{ ok: boolean }>('edit_schedule', { input }),
  runSchedule: (id: string) => invoke<{ ok: boolean; result: unknown }>('run_schedule', { id }),
  deleteSchedule: (id: string) => invoke<{ ok: boolean }>('delete_schedule', { id }),

  getTranslatorConfig: () => invoke<TranslatorConfigView>('get_translator_config'),
  updateTranslatorConfig: (input: TranslatorConfigInput) =>
    invoke<TranslatorConfigView>('update_translator_config', { input }),
  testTranslatorConfig: (input: TranslatorConfigInput) =>
    invoke<TranslatorTestResult>('test_translator_config', { input }),

  getPolicy: () => invoke<PolicyConfig>('get_policy'),
  updatePolicy: (policy: PolicyConfig) => invoke<PolicyConfig>('update_policy', { policy }),
  listAuditLogs: (limit = 100, category?: string) =>
    invoke<AuditEntry[]>('list_audit_logs', { limit, category: category || null }),
  listCatalogs: () => invoke<CatalogsView>('list_catalogs'),
  listDirectory: (path?: string) =>
    invoke<DirectoryListingView>('list_directory', { path: path || null }),

  pickNativeFolder: async (): Promise<string | null> => {
    if (!isTauri()) return null
    const selected = await open({ directory: true, multiple: false, title: '选择工作区目录' })
    return typeof selected === 'string' ? selected : null
  },

  onStateChanged: (cb: (reason: string) => void): Promise<UnlistenFn> =>
    listen<string>('dsh-bot://state-changed', (e) => cb(e.payload)),
  onDshLog: (cb: (line: string) => void): Promise<UnlistenFn> =>
    listen<string>('dsh-bot://dsh-log', (e) => cb(e.payload)),
}

export function isLoopbackUrl(raw: string): boolean {
  const trimmed = raw.trim()
  if (!trimmed) return false
  const withScheme = trimmed.includes('://') ? trimmed : `http://${trimmed}`
  try {
    const parsed = new URL(withScheme)
    const host = parsed.hostname.replace(/^\[|\]$/g, '').toLowerCase()
    return host === 'localhost' || host === '127.0.0.1' || host === '::1' || host.startsWith('127.')
  } catch {
    return false
  }
}

export function isTranslatorReady(
  cfg: Pick<TranslatorConfigView, 'enabled' | 'baseUrl' | 'model' | 'hasApiKey'> | null | undefined,
): boolean {
  if (!cfg || !cfg.enabled) return false
  if (!cfg.baseUrl.trim() || !cfg.model.trim()) return false
  return cfg.hasApiKey || isLoopbackUrl(cfg.baseUrl)
}

const auditTime = new Intl.DateTimeFormat('zh-CN', {
  month: '2-digit',
  day: '2-digit',
  hour: '2-digit',
  minute: '2-digit',
  second: '2-digit',
})

export function formatTime(iso?: string | null): string {
  if (!iso) return '—'
  const d = new Date(iso)
  if (Number.isNaN(d.getTime())) return iso
  return auditTime.format(d)
}
