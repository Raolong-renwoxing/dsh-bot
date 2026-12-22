import { useEffect, useRef, useState, type ReactNode } from 'react'
import { ArrowLeft, Check, ChevronDown, Folder, FolderOpen, Loader2, Search, X, Zap } from 'lucide-react'
import type { BotProfile, CatalogsView, DesktopSession, DshSkill, PermissionPresetId, SessionAction } from '../../lib/types'
import { api } from '../../lib/api'
import { DirectoryBrowserModal } from './DirectoryBrowserModal'
import { usePage } from './ChoiceCard'
import { Modal } from './Modal'

const access = {
  'read-only': ['只读', '可以查看文件，不能修改。'],
  'workspace-write': ['工作区内修改', '可以修改项目和允许的临时目录，超出范围时需要确认。'],
  'danger-full-access': ['完全访问', '可修改工作区以外的文件，执行操作时可能不再询问。仅在信任任务时开启。'],
}

export function permissionName(id?: string | null) {
  if (id === 'auto') return '自动审批'
  return id && Object.prototype.hasOwnProperty.call(access, id) ? access[id as PermissionPresetId][0] : id === 'custom' ? '自定义' : id || '权限未同步'
}

export function folderName(path?: string | null) {
  return path?.split(/[\\/]/).filter(Boolean).pop() || path || '选择目录'
}

export function displayTitle(session?: DesktopSession) {
  if (!session) return '新对话'
  if (/^\[.*\] 企微对话$/.test(session.title) || session.title === '当前对话') {
    return session.cwd ? `${folderName(session.cwd)} · 当前对话` : '当前对话'
  }
  return session.title
}

export function MenuButton({ label, icon, children, up = false, badge }: {
  label: string; icon: ReactNode; children: ReactNode; up?: boolean; badge?: number
}) {
  const [open, setOpen] = useState(false)
  const ref = useRef<HTMLDivElement>(null)
  const button = useRef<HTMLButtonElement>(null)
  useEffect(() => {
    if (!open) return
    const outside = (e: Event) => {
      if (!ref.current?.contains(e.target as Node)) setOpen(false)
    }
    document.addEventListener('pointerdown', outside)
    document.addEventListener('focusin', outside)
    return () => {
      document.removeEventListener('pointerdown', outside)
      document.removeEventListener('focusin', outside)
    }
  }, [open])
  return (
    <div className="action-menu" ref={ref} onKeyDown={e => {
      if (e.key === 'Escape' && open) {
        setOpen(false)
        button.current?.focus()
      }
      if (open && ['ArrowDown', 'ArrowUp'].includes(e.key)) {
        e.preventDefault()
        const items = Array.from(ref.current!.querySelectorAll<HTMLButtonElement>('.action-pop button:enabled'))
        const i = items.indexOf(document.activeElement as HTMLButtonElement)
        const next = e.key === 'ArrowDown' ? (i + 1) % items.length : (i <= 0 ? items.length : i) - 1
        items[next]?.focus()
      }
    }}>
      <button ref={button} className="icon-btn" type="button" title={label} aria-label={label}
        aria-expanded={open} onClick={() => setOpen(v => !v)}>
        {icon}{!!badge && <span className="attention-dot" />}
      </button>
      {open && <div className={`action-pop ${up ? 'is-up' : ''}`} role="group" aria-label={label}
        onClick={e => {
          if ((e.target as HTMLElement).closest('button')) {
            button.current?.focus()
            setOpen(false)
          }
        }}>{children}</div>}
    </div>
  )
}

export function TaskProgress({ session }: { session: DesktopSession }) {
  const count = session.children.length
  return (
    <div className="im-running-wrap">
      <details className="task-progress">
        <summary>
          <span className="im-pulse-dot" />
          <span className="im-running-text" role="status">正在处理 · {displayTitle(session)}</span>
          {count > 0 && <span className="task-count">{count} 个子任务</span>}
          <ChevronDown size={14} />
        </summary>
        <div className="task-list">
          <strong>{displayTitle(session)}</strong>
          {session.cwd && <small>{session.cwd}</small>}
          {session.children.map((title, i) => (
            <div key={i}><Loader2 className="db-spin" size={13} />{title === '协作任务' ? `协作任务 ${i + 1}` : title}</div>
          ))}
        </div>
      </details>
    </div>
  )
}

const labels = {
  project: '新建对话', permission: '对话权限', plan: '计划模式', skill: '使用技能', rename: '修改对话标题',
}
export type Panel = keyof typeof labels

export function SessionDialog({ panel, bot, session, catalogs, close, onDone, onSkill, onConnect, connected }: {
  panel: Panel
  bot: BotProfile
  session?: DesktopSession
  catalogs: CatalogsView | null
  connected: boolean
  close: () => void
  onDone: (message: string, resume: boolean) => void
  onSkill: (name: string) => void
  onConnect: () => void
}) {
  const [path, setPath] = useState('')
  const [browse, setBrowse] = useState(false)
  const [title, setTitle] = useState(session?.title ?? '')
  const [query, setQuery] = useState('')
  const [preset, setPreset] = useState<PermissionPresetId>()
  const [error, setError] = useState('')
  const [working, setWorking] = useState(false)
  const [skills, setSkills] = useState<DshSkill[]>()
  const [retry, setRetry] = useState(0)
  const [target] = useState(session)
  const needsSession = panel !== 'project' && !target
  const create = needsSession || panel === 'project'
  const label = create ? '新建对话' : labels[panel]
  const mode = target?.planMode
  const changed = target?.sessionId !== session?.sessionId
  const blocked = session?.running && panel !== 'skill' && panel !== 'rename'
  const matches = (s: string) => s.toLowerCase().includes(query.toLowerCase().trim())
  const options = catalogs?.permissionPresets.filter(p => Object.prototype.hasOwnProperty.call(access, p.id)) ?? []
  const workspaces = catalogs?.workspaces.filter(w => matches(w.name + ' ' + w.path)) ?? []
  const workPage = usePage(workspaces, query)
  const visibleSkills = skills?.filter(s => matches(s.name + ' ' + s.description + ' ' + (s.whenToUse ?? '')))

  const skillPage = usePage(visibleSkills ?? [], query)
  useEffect(() => {
    if (panel !== 'skill' || !target || !connected || changed) return
    let live = true
    setError('')
    void api.desktopSkills(bot.id, target.sessionId).then(list => {
      if (live) setSkills(list)
    }).catch(err => { if (live) setError(String(err)) })
    return () => { live = false }
  }, [bot.id, panel, target, connected, changed, retry])

  const apply = async (action: SessionAction, message: string) => {
    setWorking(true)
    setError('')
    try {
      await api.sessionAction(bot.id, target?.sessionId ?? null, action)
      onDone(message, needsSession)
    } catch (err) {
      setError(String(err))
      setWorking(false)
    }
  }
  const dismiss = () => { if (!working) close() }
  const search = (hint: string) => (
    <label className="tool-search">
      <Search size={15} />
      <input data-initial-focus value={query} aria-label={hint} placeholder={hint} onChange={e => setQuery(e.target.value)} />
    </label>
  )
  const confirm = (text: string, action: () => void, disabled = false, danger = false) => (
    <div className="db-row tool-actions">
      <button className="db-btn" onClick={dismiss} disabled={working}>取消</button>
      <button className={`db-btn ${danger ? 'tool-danger' : 'db-btn-primary'}`} onClick={action} disabled={working || disabled}>
        {working && <Loader2 size={14} className="db-spin" />}{text}
      </button>
    </div>
  )
  const back = path || preset
  return (
    <Modal label={label} onClose={dismiss}>
      <div className="db-modal session-dialog">
        <div className="db-row-between">
          <div className="db-row">
            {back && <button className="icon-btn" aria-label="上一步" disabled={working}
              onClick={() => { setPath(''); setPreset(undefined); setError('') }}><ArrowLeft size={17} /></button>}
            <strong>{label}</strong>
          </div>
          <button className="icon-btn" aria-label="关闭" disabled={working} onClick={dismiss}><X size={17} /></button>
        </div>
        {error && <div className="db-alert db-alert-err" role="alert">{error}</div>}
        {!connected ? <>
          <div>先连接 DSH，再选择项目和任务。</div>
          <button className="db-btn db-btn-primary" onClick={onConnect}>查看连接</button>
        </> : changed && !working ? <div>当前对话已切换，请关闭后重新打开。</div>
        : blocked ? <div>任务还在执行。结束后可以更改设置或新建对话。</div>
        : !bot.toolGroups.control && (create || panel !== 'skill') ? <div>此助手未开启控制权限，请在助手设置中查看。</div>
        : create ? path ? <>
          <div className="selection-summary">
            <strong><FolderOpen size={17} /> {folderName(path)}</strong><small>{path}</small>
          </div>
          <div>将在这个文件夹新建对话。{target && '原对话会保留，后续消息将发到新对话。'}{needsSession && `下一步是「${labels[panel]}」。`}</div>
          <div className={bot.permissionPreset === 'danger-full-access' ? 'db-alert db-alert-warn' : 'db-kpi-hint'}>
            {permissionName(bot.permissionPreset)} · {access[bot.permissionPreset][1]}
          </div>
          {confirm('确认新建', () => void apply({ kind: 'new', path, permission: bot.permissionPreset, confirmed: true },
            `已在 ${folderName(path)} 新建对话`), false, bot.permissionPreset === 'danger-full-access')}
        </> : <>
          <div>{needsSession ? `先选一个工作目录，创建对话后即可使用「${labels[panel]}」。` : '让助手在哪个文件夹里工作？'}</div>
          {search('搜索项目或路径')}
          <div className="tool-list" ref={workPage.list}>
            {workPage.visible.map(w => (
              <button key={w.path} onClick={() => setPath(w.path)}>
                <Folder size={17} /><span>{w.name}<small>{w.path}</small></span>
                {target?.cwd === w.path && <small>当前</small>}
              </button>
            ))}
            {!workspaces.length && <div className="db-empty">没有匹配的项目，可以从电脑选择。</div>}
          </div>
          {workPage.pager}
          <button className="db-btn" onClick={() => setBrowse(true)}><FolderOpen size={15} />选择其他文件夹</button>
        </> : panel === 'permission' ? preset ? <>
          <div className="selection-summary"><strong>{permissionName(target?.permissionPreset)} → {permissionName(preset)}</strong>
            <small>{target?.cwd}</small></div>
          <div className={preset === 'danger-full-access' ? 'db-alert db-alert-warn' : ''}>{access[preset][1]}</div>
          <div className="db-kpi-hint">仅更改当前 DSH 对话，企业微信中接入同一对话的消息也会使用此权限。</div>
          {confirm(preset === 'danger-full-access' ? '允许完全访问' : '确认更改', () => void apply({
            kind: 'permission', preset, confirmed: true, previous: target?.permissionPreset ?? null,
          }, '已更新对话权限'), false, preset === 'danger-full-access')}
        </> : <>
          <div className="db-kpi-hint">当前为{permissionName(target?.permissionPreset)} · {target?.cwd}</div>
          <div className="tool-list">
            {options.map(({ id }) => (
              <button key={id} disabled={id === target?.permissionPreset} onClick={() => setPreset(id as PermissionPresetId)}>
                <span>{permissionName(id)}<small>{access[id as PermissionPresetId][1]}</small></span>
                {target?.permissionPreset === id && <Check size={16} />}
              </button>
            ))}
            {!options.length && <div>当前 DSH 没有提供可切换的权限。</div>}
          </div>
        </> : panel === 'plan' ? <>
          <div>{mode ? '退出后，助手可以在当前权限范围内执行你接下来发送的任务。' : '先让助手分析需求、列出步骤。你看过方案后，可以退出计划模式再让它执行。'}</div>
          <div className="db-kpi-hint">仅影响当前对话。切换模式不会发送输入框里的内容。</div>
          {confirm(target?.planPending ? '正在切换' : mode ? '退出计划模式' : '开启计划模式',
            () => void apply({ kind: 'plan', enabled: !mode }, '已向 DSH 提交模式切换'), target?.planPending)}
        </> : panel === 'rename' ? <>
          <input className="db-input" data-initial-focus value={title} maxLength={80}
            aria-label="对话标题" onChange={e => setTitle(e.target.value)} />
          <div className="db-kpi-hint">标题将同步到 DSH。手动命名后，DSH 会保留这个标题。</div>
          {confirm('保存标题', () => void apply({ kind: 'rename', title: title.trim() }, '标题已保存'),
            !title.trim() || title.trim() === target?.title)}
        </> : <>
          {search('搜索技能')}
          <div className="db-kpi-hint">选择后会插入到输入框，补充任务再发送。</div>
          <div className="tool-list" ref={skillPage.list}>
            {error ? <button onClick={() => setRetry(n => n + 1)}>重新加载</button>
              : !visibleSkills ? <div className="db-empty">正在读取技能…</div>
              : !visibleSkills.length ? <div className="db-empty">{query ? '没有匹配的技能' : '这个对话暂无可用技能'}</div>
              : skillPage.visible.map(s => (
                <button key={s.name} onClick={() => onSkill(s.name)}>
                  <Zap size={15} /><span>{s.name}<small>{s.whenToUse || s.description}</small></span>
                </button>
              ))}
          </div>
          {skillPage.pager}
        </>}
      </div>
      {browse && <DirectoryBrowserModal open initialPath={target?.cwd ?? bot.defaultCwd}
        onClose={() => setBrowse(false)} onSelect={setPath} />}
    </Modal>
  )
}
