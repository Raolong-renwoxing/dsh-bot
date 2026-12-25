import { invoke } from '@tauri-apps/api/core'

export interface Plan {
  goal: string
  workspace: string
  newProject?: string
  session: string
  title: string
  model: string
  effort: string
  permission: string
  constraints: string
  parallel: string[]
  steps: string[]
  checks: string[]
}
export interface Task {
  id: string
  version: number
  plan: Plan
  state: string
  created: string
  updated: string
  note: string
  preference: string
  events: string[]
  output: string
  reports: string[]
  diff: string
  files: string[]
  sid: string
  copy: string
  review: string
  attempts: number
  attachments: string[]
}
export interface AgentData {
  rig: boolean
  native: boolean
  mainBusy: boolean
  lastReply?: string | null
  memories: { id: number; project: string; body: string; updated: string; essential: boolean }[]
  tasks: Task[]
  activity?: string | null
  chatKey: string
  messages: { id: string; role: string; text: string; ts: string }[]
}
export interface Connection {
  id: string
  active: boolean
  name: string
  model: string
  baseUrl: string
  key: string
  hasKey?: boolean
  headerNames?: string[]
  timeout: number
  tokens: number
  budget: number
  temperature: number
  tools: boolean
  stream: boolean
}
export const agent = {
  tasks: () => invoke<AgentData>('list_tasks'),
  task: (id: string) => invoke<Task>('get_task_detail', { id }),
  options: () => invoke<{ id: string; title: string; cwd: string }[]>('agent_sessions'),
  act: (t: Task, action: string, plan?: Plan) =>
    invoke<void>('task_action', { id: t.id, version: t.version, action, plan: plan ?? null }),
  models: <T = Connection[]>(action: string, input: object = {}) => invoke<T>('agent_models', { action, input }),
}
export const states: Record<string, string> = {
  draft: '协商中',
  ready: '待授权',
  starting: '准备中',
  running: '执行中',
  review: '主控复查',
  applying: '正在写回',
  blocked: '待处理',
  unknown: '待核对',
  failed: '失败',
  stopping: '正在停止',
  done: '已完成',
  stopped: '已停止',
  cancelled: '已取消',
}
export const effort: Record<string, string> = {
  '': '跟随默认',
  minimal: '极低',
  low: '低',
  medium: '中等',
  high: '高',
  xhigh: '超高',
  max: '最高',
}
export const active = (t: Task) => ['starting', 'running', 'review', 'applying', 'stopping'].includes(t.state)
export const editable = (t: Task) => ['draft', 'ready'].includes(t.state)
export const folder = (v: string) => v.split(/[\\/]/).filter(Boolean).pop() || '待选择'
