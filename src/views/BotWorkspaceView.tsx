import { useEffect, useRef, useState } from 'react'
import { ArrowUp, Loader2, Square, TriangleAlert, X } from 'lucide-react'
import { agent,active,editable,type Task,type Plan,type AgentData } from '../lib/agent'
import type { CatalogsView } from '../lib/types'
import { TaskCard,AgentDrawer } from './AgentTasks'
import { TaskProgress } from './components/SessionTools'
import { api } from '../lib/api'
import { resolveAvatar } from '../lib/avatars'
import type {
  AppOverview,
  AuditEntry,
  BotProfile,
  DesktopSession,
  DshStatusSnapshot,
  McpStatusSnapshot,
  MemoryEntryMeta,
} from '../lib/types'
import { DshConnectionView } from './DshConnectionView'
import { MemoryView } from './MemoryView'
import { ChatTimeline, GuideCard } from './components/ChatTimeline'
import { RichMessage } from './components/RichMessage'
import { handleWindowDragMouseDown } from './components/TitleBar'

export type BotTabId = 'chat' | 'memory' | 'executor'

const assistantActions = ['我有哪些项目？', '可以新建项目吗？', '哪些任务在执行？']

export function BotWorkspaceView(props: {
  data?:AgentData
  drawer:string
  openDrawer:(id:string)=>void
  modelName:string
  refreshTasks:()=>Promise<void>
  catalogs:CatalogsView|null
  bot?: BotProfile
  memoryBotId: string
  assistantAvatar: string
  session?: DesktopSession
  bots: BotProfile[]
  overview: AppOverview | null
  dshStatus: DshStatusSnapshot | null
  mcpStatus: McpStatusSnapshot | null
  dshLogs: string[]
  memories: MemoryEntryMeta[]
  logs: AuditEntry[]
  onRefresh: () => Promise<void>
  onToast: (msg: string, isError?: boolean) => void
  onJump: (tab: 'overview' | 'wecom' | 'bots' | 'security') => void
  tab: BotTabId
  onSelectTab: (tab: BotTabId) => void
  drafts: Map<string, string>
}) {
  const { bot, tab, onSelectTab: setTab, drafts, session } = props
  const surfaceId = '__assistant__'
  const native = props.data?.native === true
  const rig = props.data?.rig === true
  const [expanded,setExpanded]=useState(false)
  const name = native ? '小鲸' : 'DSH Bot'
  const tasks=props.data?.tasks??[]
  const proposal=tasks.find(editable)
  const [acting,setActing]=useState(false)
  const act=async(t:Task,a:string,p?:Plan)=>{
    if(acting)return
    setActing(true)
    try{
      await agent.act(t,a,p)
      if(['update','cancel','resume'].includes(a))props.openDrawer('')
      await props.refreshTasks()
    }catch(e){props.onToast(String(e),true)}
    finally{setActing(false)}
  }
  const localKey = '__local__:single:desktop:__assistant__'
  const chatKey = props.overview?.desktopChatKeys?.[surfaceId] ?? localKey
  const questions = props.overview?.pendingQuestions?.filter(q => q.chatKey === chatKey) ?? []
  const needsChatChoice = props.overview?.channels?.some(ch =>
    ch.enabled && ch.directChatIds?.length && !ch.desktopChatId)
  const chat = tab === 'chat'
  const avatar = { src: props.assistantAvatar }
  const pending = (props.overview?.pendingApprovals ?? []).filter(a => a.chatKey === chatKey)
  const [outbox, setOutbox] = useState<AuditEntry[]>([])
  const activity = props.logs.filter(entry => entry.detail?.chatKey
    ? entry.detail.chatKey === chatKey
    : chatKey === localKey && entry.detail?.botId === surfaceId)
  const received = new Set(activity.map(entry => entry.detail?.messageId).filter(Boolean))
  useEffect(() => {
    setOutbox(prev => prev.length ? prev.filter(item =>
      !props.logs.some(entry => entry.detail?.messageId === item.detail?.messageId)) : prev)
  }, [props.logs])
  const recent = activity
    .filter(
      (l) =>
        l.category === 'timeline-user' ||
        l.category === 'timeline-dsh' ||
        l.category === 'timeline-control',
    )
    .reverse()
    .concat(outbox.filter(item => !received.has(item.detail?.messageId)))
  const oldest = recent.length ? Date.parse(recent[0].ts) : Infinity
  const history:AuditEntry[]=(props.data?.messages??[]).filter(m=>Date.parse(m.ts)<oldest-2000 && !received.has(m.id)).map(m=>({
    ts:m.ts, actor:m.role,category:m.role==='user'?'timeline-user':'timeline-control',level:'info',summary:m.text,detail:{chatKey,messageId:m.id}
  }))
  const timeline=history.concat(recent)
  const guide = props.overview?.desktopGuides?.find(g => g.botId === surfaceId)
  const routePending = (props.overview?.pendingRouteConfirmations ?? []).filter(
    (p) => p.botId === surfaceId,
  )
  const [draft, setDraft] = useState(() => drafts.get(chatKey) ?? '')
  const updateDraft = (value: string) => {
    if (value) drafts.set(chatKey, value)
    else drafts.delete(chatKey)
    setDraft(value)
  }
  const [sending, setSending] = useState(false)
  const [sendSlow, setSendSlow] = useState(false)
  const [sendError, setSendError] = useState<string | null>(null)
  const [unsent, setUnsent] = useState('')
  const sendSeqRef = useRef(0)
  const slowTimerRef = useRef<number | null>(null)
  const textareaRef = useRef<HTMLTextAreaElement>(null)
  const clearSlowTimer = () => {
    if (slowTimerRef.current !== null) {
      window.clearTimeout(slowTimerRef.current)
      slowTimerRef.current = null
    }
    setSendSlow(false)
  }
  useEffect(() => () => {
    if (slowTimerRef.current !== null) window.clearTimeout(slowTimerRef.current)
  }, [])
  useEffect(() => {
    const ta = textareaRef.current
    if (!ta) return
    const fit = () => {
      ta.style.height = 'auto'
      ta.style.height = Math.min(144, ta.scrollHeight) + 'px'
    }
    fit()
    window.addEventListener('resize', fit)
    return () => window.removeEventListener('resize', fit)
  }, [draft, chat, sending])
  const [resolving, setResolving] = useState<string | null>(null)
  const resolveCard = async (confirmId: string, approve: boolean) => {
    if (resolving) return
    setResolving(confirmId)
    try {
      await api.resolveRouteConfirmation(confirmId, approve)
    } catch (e) {
      props.onToast(e instanceof Error ? e.message : String(e), true)
    } finally {
      setResolving(null)
      await props.onRefresh()
    }
  }
  const cancelSend = () => {
    void api.cancelDesktopMessage(surfaceId).catch(() => {})
  }
  const send = async (choice?: string, choiceId?: string) => {
    const text = choice ?? draft.trim()
    if (!text || sending || resolving || !props.overview) return
    const seq = ++sendSeqRef.current
    const messageId = crypto.randomUUID()
    if (!choice) {
      updateDraft('')
      setOutbox(prev => [...prev, {
        ts: new Date().toISOString(), actor: 'desktop', category: 'timeline-user', level: 'info',
        summary: text, detail: { chatKey, messageId },
      }])
      textareaRef.current?.focus()
    }
    setSendError(null)
    setSending(true)
    clearSlowTimer()
    slowTimerRef.current = window.setTimeout(() => {
      if (sendSeqRef.current === seq) setSendSlow(true)
    }, 2500)
    try {
      await api.sendDesktopMessage(surfaceId, text, chatKey, messageId, choiceId)
      if (sendSeqRef.current !== seq) return
      setSendError(null)
      void props.onRefresh()
    } catch (e) {
      if (sendSeqRef.current !== seq) return
      const msg = e instanceof Error ? e.message : String(e)
      setSendError(msg)
      if (!choice) {
        setOutbox(prev => prev.filter(item => item.detail?.messageId !== messageId))
        if (!drafts.get(chatKey)) updateDraft(draft)
        else setUnsent(prev => [prev, draft].filter(Boolean).join('\n'))
      }
      void props.onRefresh()
      props.onToast(msg, true)
    } finally {
      if (sendSeqRef.current === seq) {
        clearSlowTimer()
        setSending(false)
      }
    }
  }

  const parseConfirmCard = (heading: string): { intent?: string; command?: string; note?: string } | null => {
    let intent: string | undefined
    let command: string | undefined
    const extras: string[] = []
    for (const line of heading.split('\n')) {
      const t = line.trim()
      if (t.startsWith('- **意图**：')) intent = t.slice('- **意图**：'.length).replace(/\*\*/g, '').replace(/`/g, '').trim()
      else if (t.startsWith('- **将执行**：')) command = t.slice('- **将执行**：'.length).trim()
      else if (t && !t.startsWith('请确认意图与即将执行的命令')) extras.push(t)
    }
    if (!intent && !command) return null
    return { intent, command, note: extras.join('\n') || undefined }
  }

  return (
    <div className={chat?'ag-layout':undefined}>
    <div className={`bot-workspace ${chat ? 'is-flow' : ''}`}>
      <header className="bot-header" onMouseDown={handleWindowDragMouseDown}>
        {chat ? (
          <>
          <button className="ag-profile" onClick={()=>props.onJump('overview')} title="主控模型设置">
            <img width={34} height={34} src={avatar.src} alt="" draggable={false} />
            <span><strong>{name}</strong><small>{rig ? 'Rig · '+(props.modelName||'设置主控模型') : native ? (props.data?.mainBusy ? '正在回复…' : props.dshStatus?.state==='connected' ? 'DSH 原生会话' : 'DSH 未连接') : props.modelName||'尚未启用模型 · 前往设置'}</small></span>
          </button>
          {native && <button className="header-detail" onClick={()=>setTab('memory')}>记忆</button>}
          <button className="header-detail" onClick={()=>props.openDrawer('all')}>任务中心 {tasks.filter(active).length||''}</button>
          </>
        ) : <>
          <strong>{tab === 'executor' ? 'DSH 连接器' : '记忆'}</strong>
          <div className="header-actions">
            {tab === 'executor' && <button className="header-detail" onClick={() => props.onJump('bots')}>执行模型与权限</button>}
            <button className="header-detail" onClick={() => setTab('chat')}>返回对话</button>
          </div>
        </>}
      </header>

      <section className="bot-panel">
        {chat && (
          <>
            <ChatTimeline entries={timeline}
              cards={tasks.filter((t,i)=>i<16||active(t)||editable(t)).reverse().map(t=>({id:t.id,ts:editable(t)?t.updated:t.created,card:<TaskCard key={t.id} t={t} act={act} busy={acting||sending||(editable(t)&&props.drawer===t.id)} open={props.openDrawer}/>}))} avatar={avatar.src} name={name} executorAvatar={resolveAvatar(bot?.avatar.avatarId ?? "penguin-detective").src}
              pendingKey={questions[0]?.id ?? pending[0]?.id ?? guide?.id ?? routePending[routePending.length - 1]?.confirmId ?? (tasks[0] && tasks[0].id+tasks[0].state)}>
              {guide && <GuideCard key={guide.id} guide={guide} onReply={choice => void send(choice, guide.id)} busy={sending} />}
              {questions.map(q => <GuideCard key={q.id.replace(/-\d+$/, '')} guide={{ ...q, botId: surfaceId, canBack: false }}
                onReply={choice => void send(choice,q.id)} busy={sending} />)}
              {pending.map(a => <div className="im-row" key={a.id}>
                <div className="im-confirm-card is-danger">
                  <strong>{a.title}</strong><RichMessage content={a.reason} />
                  <div className="im-confirm-actions">
                    <button className="db-btn db-btn-primary" disabled={sending} onClick={() => void send('批准',a.id)}>允许一次</button>
                    <button className="db-btn" disabled={sending} onClick={() => void send('拒绝',a.id)}>拒绝</button>
                  </div>
                </div>
              </div>)}
              {routePending.map((p) => {
                const parsed = parseConfirmCard(p.heading)
                return (
                  <div className="im-row" key={p.confirmId}>
                    <img className="im-avatar" src={avatar.src} alt="" />
                    <div className="im-col">
                      <span className="im-source">
                        <strong>{name}</strong>
                        <span>待确认</span>
                      </span>
                      <div className={`im-confirm-card${p.guardOverride ? ' is-danger' : ''}`}>
                        {parsed ? (
                          <div className="im-confirm-kv">
                            {parsed.intent && (
                              <div className="im-confirm-kv-row">
                                <span className="im-confirm-k">意图</span>
                                <span className="im-confirm-v">{parsed.intent}</span>
                              </div>
                            )}
                            {parsed.command && (
                              <div className="im-confirm-kv-row">
                                <span className="im-confirm-k">将执行</span>
                                <div className="im-confirm-v"><RichMessage content={parsed.command} /></div>
                              </div>
                            )}
                            {parsed.note && <div className="im-confirm-note"><RichMessage content={parsed.note} /></div>}
                          </div>
                        ) : (
                          <RichMessage content={p.heading} />
                        )}
                        <div className="im-confirm-actions">
                          {p.canBack && <button className="db-btn" disabled={sending || !!resolving}
                            onClick={() => void send('上一步',p.confirmId)}>上一步</button>}
                          <button
                            type="button"
                            className="db-btn db-btn-primary im-confirm-approve"
                            disabled={sending || resolving !== null}
                            onClick={() => void resolveCard(p.confirmId, true)}
                          >
                            {resolving === p.confirmId && <Loader2 size={13} className="db-spin" />}
                            {p.reopenQuote ? '在原目录新建对话' : p.guardOverride ? '确认高风险操作' : '确认执行'}
                          </button>
                          <button
                            type="button"
                            className="db-btn im-confirm-cancel"
                            disabled={sending || resolving !== null}
                            onClick={() => void resolveCard(p.confirmId, false)}
                          >
                            取消
                          </button>
                        </div>
                      </div>
                    </div>
                  </div>
                )
              })}
            </ChatTimeline>
            {session?.running && <TaskProgress key={session.sessionId} session={session} />}
            <div className="im-composer is-assistant">
              {needsChatChoice && <button className="db-btn" onClick={() => props.onJump('wecom')}>
                选择要与桌面同步的企微单聊
              </button>}
              {unsent && <button className="db-btn" onClick={() => {
                updateDraft([draft, unsent].filter(Boolean).join('\n'))
                setUnsent('')
                textareaRef.current?.focus()
              }}>追加上次未发送的内容</button>}
              {sendError && (
                <div className="im-send-error" role="alert">
                  <TriangleAlert size={14} style={{ flexShrink: 0, marginTop: 1 }} />
                  <span className="im-send-error-text">{sendError}</span>
                  <button
                    type="button"
                    className="im-send-error-close"
                    aria-label="关闭提示"
                    onClick={() => setSendError(null)}
                  >
                    <X size={13} />
                  </button>
                </div>
              )}
              <div className="im-shortcuts" role="group" aria-label="快捷指令"
                onWheel={e => {
                  if (!e.deltaX && !e.ctrlKey) e.currentTarget.scrollLeft += e.deltaY
                }}>
                {rig && <button aria-expanded={expanded} onClick={()=>setExpanded(v=>!v)}>{expanded?'收起':'＋ 工具'}</button>}
                {rig && !expanded && <button onClick={()=>void send('当前会话')} disabled={sending} title={session?.cwd || undefined}>{session?.title || '当前项目'}</button>}
                {rig && !expanded ? null : native ? <>
                  {props.data?.mainBusy && <button disabled={sending} onClick={()=>void send('/停止主会话')}>停止回复</button>}
                  {props.data?.lastReply && !props.data.mainBusy && !draft && <button onClick={()=>{
                    updateDraft('/执行 '+props.data?.lastReply)
                    textareaRef.current?.focus()
                  }}>用上条回复拟任务</button>}
                  {['菜单','项目列表','会话列表','当前会话'].map(action=>
                    <button key={action} disabled={sending || !!resolving} onClick={()=>void send(action)}>{action}</button>)}
                  {['执行','记住','项目记住','回忆'].map(action=>
                    <button key={action} onClick={()=>{updateDraft('/'+action+' '+draft.replace(/^\/(执行|记住|项目记住|回忆)\s+/,''));textareaRef.current?.focus()}}>{action}</button>)}
                  <button disabled={sending||props.data?.mainBusy} onClick={()=>void send('/新主会话')}>新主会话</button>
                </> : proposal?<button onClick={()=>props.openDrawer(proposal.id)}>{proposal.plan.newProject?'查看新建目录':'调整当前方案'}</button>:assistantActions.map(action => (
                  <button type="button" key={action} disabled={sending || !!resolving}
                    onClick={() => void send(action)}>{action}</button>
                ))}
              </div>
              <div className={`im-composer-card ${sending ? 'is-sending' : ''}`}>
                <textarea
                  ref={textareaRef}
                  value={draft}
                  onChange={(e) => updateDraft(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
                      e.preventDefault()
                      void send()
                    }
                  }}
                  placeholder={questions.length ? '回复问题，或在上方选择…' : rig?'问小鲸，或直接说要操作哪个项目…':native?'和小鲸聊聊，或用 /执行 任务 交给工作会话…':proposal?'直接告诉我想调整的地方…':'告诉我你想完成什么…'}
                  rows={1}
                  aria-label="输入指令"
                />
                {sending ? (
                  <button
                    type="button"
                    className="im-cancel-btn"
                    onClick={cancelSend}
                    aria-label="取消发送"
                  >
                    <Square size={11} fill="currentColor" />
                    <span>取消</span>
                  </button>
                ) : (
                  <button
                    type="button"
                    className="im-send-btn"
                    onClick={() => void send()}
                    disabled={!draft.trim() || !!resolving || !props.overview}
                    aria-label="发送"
                  >
                    <ArrowUp size={19} strokeWidth={2.3} />
                  </button>
                )}
              </div>
                {sending && (
                  <span className="im-sending-status" role="status">
                    <Loader2 size={13} className="db-spin" />
                    {props.data?.activity || (sendSlow ? '正在等待主控回复…' : '正在理解需求…')}
                  </span>
                )}
            </div>
          </>
        )}

        {tab === 'memory' && native && <section className="ag-settings">
          <h2>小鲸的长期记忆</h2>
          <p>显示本对话及当前项目最近 200 条。最新条目优先常驻，超过 8 KiB 的条目可用「/记忆 关键词」查找。删除后相关主会话重新开始，原聊天记录保留。</p>
          {!props.data?.memories.length && <p>还没有记忆。回到聊天发送「/记住 内容」或「/项目记住 内容」。</p>}
          {props.data?.memories.map(note=><div key={note.id} className="ag-note">
            <div><small>#{note.id} · {note.project || '本对话'} · {note.essential?'常驻':'可检索'}</small>
              <div>{note.body}</div></div>
            <button className="db-btn" disabled={sending||props.data?.mainBusy} onClick={()=>void send('/忘记 '+note.id)}>忘记</button>
          </div>)}
        </section>}
        {tab === 'memory' && (
          <MemoryView
            key={props.memoryBotId}
            memories={props.memories.filter(m => m.botId === props.memoryBotId)}
            bots={props.bots}
            onRefresh={props.onRefresh}
            onToast={props.onToast}
            initialBotFilter={props.memoryBotId}
          />
        )}

        {tab === 'executor' && (
          <DshConnectionView
            dshStatus={props.dshStatus}
            mcpStatus={props.mcpStatus}
            logs={props.dshLogs}
            onRefresh={props.onRefresh}
            onToast={props.onToast}
          />
        )}

      </section>
    </div>
    {chat&&props.drawer&&<AgentDrawer selected={props.drawer} tasks={tasks} catalogs={props.catalogs} act={act} open={props.openDrawer} busy={acting||sending} close={()=>props.openDrawer('')}/>}
    </div>
  )
}
