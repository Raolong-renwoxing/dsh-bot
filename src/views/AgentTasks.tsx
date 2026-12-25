import { useEffect, useState } from 'react'
import { X, FolderOpen, Bot, ChevronRight, Play, ListChecks, Square } from 'lucide-react'
import { active, agent, editable, effort, folder, states, type Task, type Plan } from '../lib/agent'
import type { CatalogsView } from '../lib/types'
import { RichMessage } from './components/RichMessage'

type Actions = { act: (t: Task, a: string, p?: Plan) => void; busy: boolean; open: (id: string) => void }

function TaskActions({ t, act, busy, open, close }: Actions & { t: Task; close?: () => void }) {
  const btn = (a: string, label: string, main = false) => (
    <button
      type="button"
      className={'db-btn' + (main ? ' db-btn-primary' : '')}
      disabled={busy}
      onClick={() => act(t, a)}
    >
      {a === 'start' ? <Play size={13} /> : a === 'stop' ? <Square size={12} /> : null}
      {label}
    </button>
  )
  return (
    <div className="ag-actions">
      {t.state === 'draft' && btn('confirm', '确认方案', true)}
      {t.state === 'unknown' && btn('reconcile', '核对状态')}
      {t.state === 'ready' && btn('start', '开始执行', true)}
      {close ? (
        <button className="db-btn" onClick={close}>
          返回对话
        </button>
      ) : (
        <button className="db-btn" onClick={() => open(t.id)}>
          {editable(t) && !t.plan.newProject ? '调整方案' : '查看详情'}
        </button>
      )}
      {editable(t) && btn('cancel', '取消')}
      {['running', 'starting', 'review'].includes(t.state) && btn('stop', '停止')}
      {!t.plan.newProject &&
        ['done', 'failed', 'stopped', 'blocked', 'cancelled'].includes(t.state) &&
        btn('resume', '继续调整')}
      {t.preference && editable(t) && btn('remember', '记住偏好')}
    </div>
  )
}
export function TaskCard({ t, ...actions }: Actions & { t: Task; close?: () => void }) {
  const p = t.plan
  return (
    <article className="ag-card" data-state={t.state}>
      <div className="ag-row">
        <span className="ag-status">{states[t.state]}</span>
        <small>方案 v{t.version}</small>
      </div>
      <h3>{p.goal}</h3>
      {p.newProject ? (
        <>
          <div className="ag-constraint">
            {p.workspace.replace(/[\\/]+$/, '')}\{p.newProject}
          </div>
          <p>只创建空文件夹，不调用 DSH，不覆盖已有文件。</p>
          {editable(t) && <div className="ag-muted">如需更改位置或名称，直接在对话中告诉主控。</div>}
        </>
      ) : (
        <>
          <div className="ag-meta">
            <FolderOpen size={15} />
            <span title={p.workspace}>{folder(p.workspace)}</span> · {p.session ? '续用' : '新建'} {p.title}
          </div>
          <div className="ag-meta">
            <Bot size={15} />
            DSH · {p.model || '默认模型'} · 强度 {effort[p.effort]} ·{' '}
            {p.permission === 'read-only' ? '只读' : '工作区内修改'}
          </div>
          {editable(t) && (
            <>
              {p.parallel?.length > 0 && <div className="ag-constraint">并行执行 · {p.parallel.join('、')}</div>}
              <ol>
                {p.steps.map((s, i) => (
                  <li key={i}>{s}</li>
                ))}
              </ol>
              <div>验收 · {p.checks.join('、')}</div>
              {p.constraints && <div className="ag-constraint">约束 · {p.constraints}</div>}
              {t.attachments.length > 0 && <div>附件 · {t.attachments.map(folder).join('、')}</div>}
              {p.permission === 'workspace-write' && (
                <div className="ag-muted">在独立副本执行，验证通过且无冲突时自动合回。</div>
              )}
              {t.state === 'ready' && <div className="ag-muted">目标目录 · {p.workspace}</div>}
            </>
          )}
        </>
      )}
      {t.state !== 'draft' && <p>{t.note}</p>}
      {t.preference && <p>以后记住这个偏好？{t.preference}</p>}
      <TaskActions t={t} {...actions} />
    </article>
  )
}
function PlanEditor({ t, catalogs, act, busy }: Actions & { t: Task; catalogs: CatalogsView | null }) {
  const [p, set] = useState(t.plan)
  const [sessions, load] = useState<{ id: string; title: string; cwd: string }[]>([])
  useEffect(() => {
    void agent
      .options()
      .then(load)
      .catch(() => load([]))
  }, [])
  const field = (k: 'goal' | 'steps' | 'constraints' | 'checks' | 'parallel' | 'title', label: string) => {
    const multi = k === 'steps' || k === 'checks' || k === 'parallel'
    return (
      <label>
        {label}
        <textarea
          rows={k === 'title' ? 1 : 3}
          value={multi ? (p[k] ?? []).join('\n') : p[k]}
          onChange={(e) => set({ ...p, [k]: multi ? e.target.value.split('\n') : e.target.value })}
        />
      </label>
    )
  }
  return (
    <div className="ag-form">
      {field('goal', '目标')}
      <label>
        项目目录
        <select value={p.workspace} onChange={(e) => set({ ...p, workspace: e.target.value, session: '' })}>
          <option value="">选择项目</option>
          {p.workspace && !catalogs?.workspaces.some((w) => w.path === p.workspace) && (
            <option value={p.workspace}>{p.workspace}</option>
          )}
          {catalogs?.workspaces.map((w) => (
            <option key={w.path} value={w.path}>
              {w.name} · {w.path}
            </option>
          ))}
        </select>
      </label>
      <label>
        权限
        <select value={p.permission} onChange={(e) => set({ ...p, permission: e.target.value, session: '' })}>
          <option value="read-only">只读</option>
          <option value="workspace-write">工作区内修改 · 独立副本</option>
        </select>
      </label>
      <label>
        DSH 会话
        <select
          value={p.session}
          disabled={p.permission !== 'read-only'}
          onChange={(e) =>
            set({
              ...p,
              session: e.target.value,
              title: sessions.find((s) => s.id === e.target.value)?.title || p.goal,
            })
          }
        >
          <option value="">新建会话</option>
          {sessions
            .filter((s) => s.cwd === p.workspace)
            .map((s) => (
              <option key={s.id} value={s.id}>
                {s.title}
              </option>
            ))}
        </select>
      </label>
      {!p.session && field('title', '会话名称')}
      <label>
        执行模型
        <select value={p.model} onChange={(e) => set({ ...p, model: e.target.value, effort: '' })}>
          <option value="">跟随 DSH 默认</option>
          {catalogs?.models.map((m) => (
            <option key={m.provider + '/' + m.model} value={m.provider + '/' + m.model}>
              {m.name || m.model} · {m.provider}
            </option>
          ))}
        </select>
      </label>
      <label>
        思考强度
        <select disabled={!p.model} value={p.effort} onChange={(e) => set({ ...p, effort: e.target.value })}>
          {Object.entries(effort).map(([v, label]) => (
            <option key={v} value={v}>
              {label}
            </option>
          ))}
        </select>
      </label>
      {field('parallel', '并行子目标（可选，每行一个，最多四个）')}
      {field('steps', '执行步骤（每行一项）')}
      {field('checks', '验收条件（每行一项）')}
      {field('constraints', '约束')}
      <button
        className="db-btn db-btn-primary"
        disabled={busy}
        onClick={() =>
          act(t, 'update', {
            ...p,
            parallel: (p.parallel ?? []).filter((s) => s.trim()),
            steps: p.steps.filter((s) => s.trim()),
            checks: p.checks.filter((s) => s.trim()),
          })
        }
      >
        保存并重新确认
      </button>
    </div>
  )
}
export function AgentDrawer({
  tasks,
  selected,
  close,
  catalogs,
  ...actions
}: Actions & { tasks: Task[]; selected: string; close: () => void; catalogs: CatalogsView | null }) {
  const item = tasks.find((t) => t.id === selected)
  const [detail, setDetail] = useState<Task>()
  const [tab, setTab] = useState('概览')
  const [filter, setFilter] = useState('全部')
  const [project, setProject] = useState('')
  useEffect(() => {
    let alive = true
    if (item)
      void agent
        .task(item.id)
        .then((t) => {
          if (alive) setDetail(t)
        })
        .catch(() => setDetail(undefined))
    return () => {
      alive = false
    }
  }, [item?.version, selected])
  useEffect(() => {
    setTab('概览')
  }, [selected])
  useEffect(() => {
    const escape = (e: KeyboardEvent) => {
      if (e.key === 'Escape') close()
    }
    window.addEventListener('keydown', escape)
    return () => window.removeEventListener('keydown', escape)
  }, [close])
  const t = detail?.id === selected && detail.version === item?.version ? detail : item
  return (
    <aside className="ag-drawer" aria-label="任务详情">
      <div className="ag-row">
        <strong>
          {!item ? '任务中心' : item.plan.newProject ? '项目目录' : editable(item) ? '调整执行方案' : '执行详情'}
        </strong>
        <button className="icon-btn" onClick={close} aria-label="关闭任务详情">
          <X size={18} />
        </button>
      </div>
      {!t ? (
        <>
          <div className="ag-tabs">
            {['全部', '进行中', '待处理', '已完成'].map((k) => (
              <button key={k} aria-pressed={filter === k} onClick={() => setFilter(k)}>
                {k}
              </button>
            ))}
          </div>
          <select value={project} onChange={(e) => setProject(e.target.value)} aria-label="按项目筛选">
            <option value="">全部项目</option>
            {[...new Set(tasks.map((t) => t.plan.workspace).filter(Boolean))].map((p) => (
              <option key={p} value={p}>
                {p}
              </option>
            ))}
          </select>
          {!tasks.length && <p>还没有任务。在对话中告诉我你想完成什么。</p>}
          {tasks
            .filter(
              (t) =>
                (!project || t.plan.workspace === project) &&
                (filter === '全部' ||
                  (filter === '进行中'
                    ? active(t)
                    : filter === '已完成'
                      ? t.state === 'done'
                      : editable(t) || ['unknown', 'failed', 'blocked'].includes(t.state))),
            )
            .map((t) => (
              <button className="ag-list" key={t.id} onClick={() => actions.open(t.id)}>
                <ListChecks size={18} />
                <span>
                  {t.plan.goal}
                  <small>
                    {folder(t.plan.workspace)} · {states[t.state]}
                  </small>
                </span>
                <ChevronRight size={16} />
              </button>
            ))}
        </>
      ) : (
        <>
          <button className="quiet-link" onClick={() => actions.open('all')}>
            ‹ 所有任务
          </button>
          {t.plan.newProject ? (
            <TaskCard t={t} {...actions} close={close} />
          ) : editable(t) ? (
            <PlanEditor {...actions} t={t} key={t.id + t.version} catalogs={catalogs} />
          ) : (
            <>
              <h3>{t.plan.goal}</h3>
              <span className="ag-status">{states[t.state]}</span>
              <div className="ag-tabs">
                {['概览', '过程', '变更', '输出'].map((k) => (
                  <button key={k} aria-pressed={tab === k} onClick={() => setTab(k)}>
                    {k}
                  </button>
                ))}
              </div>
              {tab === '概览' && (
                <>
                  <p>{t.note}</p>
                  <p>{t.plan.workspace}</p>
                  <p>
                    DSH · {t.plan.model || '默认模型'} · {effort[t.plan.effort]}
                  </p>
                  <p>会话 · {t.sid || '尚未创建'}</p>
                  {t.copy && <p>工作副本 · {t.copy}</p>}
                  <ol>
                    {t.plan.steps.map((s, i) => (
                      <li key={i}>{s}</li>
                    ))}
                  </ol>
                  <p>验收 · {t.plan.checks.join('、')}</p>
                  <p>{t.plan.constraints}</p>
                  {t.review && <p>复查 · {t.review}</p>}
                </>
              )}
              {tab === '过程' && (
                <ol className="ag-events">
                  {t.events.map((e, i) => (
                    <li key={i}>{e}</li>
                  ))}
                </ol>
              )}
              {tab === '变更' && (
                <>
                  <p>{t.files.join('、') || '暂无变更记录'}</p>
                  <pre>{t.diff}</pre>
                </>
              )}
              {tab === '输出' && (
                <>
                  <RichMessage content={t.output || '等待 DSH 回传'} />
                  {t.reports.slice(0, -1).map((r, i) => (
                    <details key={i}>
                      <summary>第 {i + 1} 轮</summary>
                      <RichMessage content={r} />
                    </details>
                  ))}
                </>
              )}
              <TaskActions {...actions} t={t} close={close} />
            </>
          )}
        </>
      )}
    </aside>
  )
}
