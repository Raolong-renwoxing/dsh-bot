import {
  ArrowRight,
  CheckCircle2,
  MessageSquare,
  Plug,
  QrCode,
  Sparkles,
  TriangleAlert,
  UserCheck,
} from 'lucide-react'
import { formatTime, isTranslatorReady } from '../lib/api'
import type {
  AppOverview,
  PolicyConfig,
  TranslatorConfigView,
} from '../lib/types'
import { TranslatorSetupCard, translatorProviderLabel } from './TranslatorSetupCard'

type StepState = 'ready' | 'pending' | 'error'

interface SetupStep {
  id: string
  title: string
  state: StepState
  summary: string
  actionLabel: string
  onAction: () => void
  actionDisabled?: boolean
  icon: typeof Plug
}

const STATE_BADGE: Record<StepState, { className: string; text: string }> = {
  ready: { className: 'db-badge db-badge-green', text: '已就绪' },
  pending: { className: 'db-badge db-badge-amber', text: '未就绪' },
  error: { className: 'db-badge db-badge-red', text: '异常' },
}

export function scrollToTranslator() {
  const panel = document.getElementById('translator-setup')
  const section = panel?.closest('details')
  if (section) section.open = true
  panel?.scrollIntoView({ behavior: 'smooth', block: 'start' })
}

export function OverviewView(props: {
  overview: AppOverview | null
  policy: PolicyConfig | null
  translator: TranslatorConfigView | null
  translatorError: string | null
  onJump: (tab: string) => void
  onOpenQr: () => void
  onNewBot: () => void
  onTranslatorSaved: (config: TranslatorConfigView) => void
  onRetryTranslator: () => void
  onToast: (msg: string, isError?: boolean) => void
}) {
  const ov = props.overview
  const channels = ov?.channels ?? []
  const wecomOnline = channels.filter((c) => c.state === 'connected').length

  // --- Step 1: 连接执行器 -------------------------------------------------
  const dsh = ov?.dsh
  const executorStep: SetupStep = {
    id: 'executor',
    title: '连接执行器',
    icon: Plug,
    state:
      dsh?.state === 'connected'
        ? 'ready'
        : dsh?.state === 'error'
          ? 'error'
          : 'pending',
    summary:
      dsh?.state === 'connected'
        ? 'DSH 已连接，可以执行任务。'
        : dsh?.state === 'starting' || dsh?.state === 'connecting'
          ? '正在连接执行器，稍等一下。'
          : dsh?.state === 'error'
            ? `执行器连接出错${dsh.lastError ? `：${dsh.lastError}` : ''}，进去看看。`
            : '连接 DSH 以执行任务。',
    actionLabel: dsh?.state === 'connected' ? '查看连接' : '去连接',
    onAction: () => props.onJump('dsh'),
  }

  // --- Step 2: 添加企微机器人 ---------------------------------------------
  const wecomStep: SetupStep = {
    id: 'wecom',
    title: '添加企微机器人',
    icon: MessageSquare,
    state:
      wecomOnline > 0
        ? 'ready'
        : channels.some((c) => c.state === 'error')
          ? 'error'
          : 'pending',
    summary:
      wecomOnline > 0
        ? `${wecomOnline} 个机器人在线，能在企微里收发消息。`
        : channels.length > 0
          ? `已添加 ${channels.length} 个机器人，但现在不在线，进去看看原因。`
          : '使用企业微信扫码创建机器人。',
    actionLabel:
      channels.length === 0 ? '扫码添加' : wecomOnline > 0 ? '查看机器人' : '去看看',
    onAction: channels.length === 0 ? props.onOpenQr : () => props.onJump('wecom'),
  }

  // --- Step 3: 配置理解模型 -----------------------------------------------
  const translator = props.translator
  const translatorReady = isTranslatorReady(translator)
  const translatorStep: SetupStep = {
    id: 'translator',
    title: '配置理解模型',
    icon: Sparkles,
    state:
      translatorReady
        ? 'ready'
        : props.translatorError && !translator
          ? 'error'
          : 'pending',
    summary:
      translatorReady && translator
        ? `${translatorProviderLabel(translator.provider)} · ${translator.model}`
        : props.translatorError && !translator
          ? '已保存的配置没读出来，重新读取或在下面重新配置。'
          : translator && !translator.enabled
            ? '理解模型已关闭，当前使用本地规则。'
            : '选择服务并配置 API Key，启用语义理解。',
    actionLabel:
      props.translatorError && !translator
        ? '重新读取'
        : translatorReady
          ? '调整配置'
          : '去配置',
    onAction:
      props.translatorError && !translator ? props.onRetryTranslator : scrollToTranslator,
  }

  // --- Step 4: 绑定使用人 ---------------------------------------------------
  const boundIds = new Set<string>()
  let allowAll = props.policy?.allowAllUsers ?? false
  for (const channel of channels) {
    channel.allowedUserIds.forEach((id) => boundIds.add(id))
    channel.groupAllowFrom.forEach((id) => boundIds.add(id))
    if (channel.allowAllUsers) allowAll = true
  }
  if (props.policy) {
    Object.values(props.policy.allowedUserIds).forEach((ids) =>
      ids.forEach((id) => boundIds.add(id)),
    )
  }
  const bound = boundIds.size > 0 || allowAll
  const bindingStep: SetupStep = {
    id: 'binding',
    title: '绑定使用人',
    icon: UserCheck,
    state: bound ? 'ready' : 'pending',
    summary: allowAll && boundIds.size === 0
      ? '现在所有人都能发送任务。建议只绑定你自己，在企微机器人页调整。'
      : boundIds.size > 0
        ? `已绑定 ${boundIds.size} 位使用人，只有他们能发送任务。`
        : channels.length === 0
          ? '先添加企微机器人，再绑定谁能发送任务。'
          : '还没绑定谁能发送任务。去企微机器人页保存后，在企微里给机器人发一条消息即可完成绑定；手填 ID 在高级选项里，一般用不上。',
    actionLabel: bound ? '查看绑定' : '去绑定',
    onAction: () => props.onJump('wecom'),
    actionDisabled: channels.length === 0 && !bound,
  }

  const steps = [executorStep, wecomStep, translatorStep, bindingStep]
  const readyCount = steps.filter((s) => s.state === 'ready').length
  const nextStep = steps.find((s) => s.state !== 'ready')
  const remaining = steps.length - readyCount

  const conclusion = !nextStep
    ? '工作区已就绪'
    : nextStep.state === 'error'
      ? `有一步出问题了：${nextStep.title}`
      : remaining === 1
        ? `还差一步：${nextStep.title}`
        : `还差 ${remaining} 步，先从「${nextStep.title}」开始`
  const conclusionHint = !nextStep
    ? '可以在这里或通过企业微信向 Bot 发送任务。'
    : nextStep.summary

  return (
    <div className="db-col" style={{ gap: 18 }}>
      <section className="setup-hero">
        <div>
          <div className="setup-hero-title">{conclusion}</div>
          <div className="setup-hero-hint">{conclusionHint}</div>
          <div className="setup-progress" aria-label={`已完成 ${readyCount} / ${steps.length} 步`}>
            {steps.map((step) => (
              <span
                key={step.id}
                className={`setup-progress-dot is-${step.state}`}
                title={`${step.title}：${STATE_BADGE[step.state].text}`}
              />
            ))}
            <span className="db-kpi-hint">
              已完成 {readyCount} / {steps.length} 步
            </span>
          </div>
        </div>
        {nextStep ? (
          <button
            type="button"
            className="db-btn db-btn-primary setup-hero-cta"
            disabled={nextStep.actionDisabled}
            onClick={nextStep.onAction}
          >
            {nextStep.id === 'wecom' && channels.length === 0 ? (
              <QrCode size={15} />
            ) : null}
            {nextStep.actionLabel}
            <ArrowRight size={15} />
          </button>
        ) : (
          <button
            type="button"
            className="db-btn setup-hero-cta"
            onClick={() => props.onJump('wecom')}
          >
            查看企微机器人
            <ArrowRight size={15} />
          </button>
        )}
      </section>

      <section className="db-card setup-steps-card">
        {steps.map((step, index) => {
          const Icon = step.icon
          const badge = STATE_BADGE[step.state]
          const isNext = nextStep?.id === step.id
          return (
            <div key={step.id} className={`setup-step ${isNext ? 'is-next' : ''}`}>
              <span className={`setup-step-icon is-${step.state}`}>
                {step.state === 'ready' ? (
                  <CheckCircle2 size={17} />
                ) : step.state === 'error' ? (
                  <TriangleAlert size={17} />
                ) : (
                  <Icon size={17} />
                )}
              </span>
              <div className="setup-step-body">
                <div className="db-row" style={{ gap: 8 }}>
                  <span className="setup-step-index">第 {index + 1} 步</span>
                  <strong>{step.title}</strong>
                  <span className={badge.className}>{badge.text}</span>
                </div>
                <div className="db-kpi-hint">{step.summary}</div>
              </div>
              <button
                type="button"
                className={`db-btn ${isNext ? 'db-btn-primary' : ''}`}
                disabled={step.actionDisabled}
                onClick={step.onAction}
              >
                {step.actionLabel}
              </button>
            </div>
          )
        })}
      </section>

      <details className="fold-panel">
        <summary>理解模型设置</summary>
        <TranslatorSetupCard
        config={props.translator}
        loadError={props.translatorError}
        onSaved={props.onTranslatorSaved}
        onRetryLoad={props.onRetryTranslator}
        onToast={props.onToast}
        />
      </details>

      {ov && ov.pendingApprovals.length > 0 && (
        <section className="db-card" style={{ borderColor: 'rgba(245, 158, 11, 0.45)' }}>
          <div className="db-row-between">
            <strong>待你确认（{ov.pendingApprovals.length}）</strong>
            <span className="db-badge db-badge-amber">在企微里回复即可确认</span>
          </div>
          {ov.pendingApprovals.map((a) => (
            <div key={a.id} className="db-alert db-alert-warn">
              <strong>{a.title}</strong> — {a.reason}
              <span className="db-kpi-hint" style={{ marginLeft: 8 }}>
                {formatTime(a.createdAt)}
              </span>
            </div>
          ))}
        </section>
      )}

      <details className="fold-panel">
        <summary>最近动态和更多设置</summary>
        <section className="db-card">
        <div className="db-row-between">
          <strong>最近动态</strong>
          <button
            type="button"
            className="quiet-link"
            onClick={() => props.onJump('security')}
          >
            查看全部 <ArrowRight size={12} />
          </button>
        </div>
        {!ov?.recentAudit?.length ? (
          <div className="db-kpi-hint">暂无动态。配好上面四步后，这里会记录机器人做过的事。</div>
        ) : (
          <div className="activity-list">
            {ov.recentAudit.slice(0, 6).map((item, i) => (
              <div key={i} className="activity-row">
                <span
                  className={`db-dot ${
                    item.level === 'error'
                      ? 'db-dot-error'
                      : item.level === 'warn'
                        ? 'db-dot-starting'
                        : 'db-dot-connected'
                  }`}
                />
                <span className="activity-summary" title={item.summary}>{item.summary.replace(/^#{1,6}\s+/, '')}</span>
                {item.level !== 'info' && (
                  <span
                    className={`db-badge ${item.level === 'error' ? 'db-badge-red' : 'db-badge-amber'}`}
                  >
                    {item.level === 'error' ? '异常' : '注意'}
                  </span>
                )}
                <span className="db-kpi-hint activity-time">{formatTime(item.ts)}</span>
              </div>
            ))}
          </div>
        )}
      </section>

      <div className="quiet-links">
        <button type="button" className="quiet-link" onClick={() => props.onJump('bots')}>
          助手人设 {ov?.botsCount ?? 0} 个
        </button>
        <button type="button" className="quiet-link" onClick={props.onNewBot}>
          新建助手人设
        </button>
        <button type="button" className="quiet-link" onClick={() => props.onJump('schedules')}>
          定时任务 {ov?.activeSchedulesCount ?? 0} / {ov?.schedulesCount ?? 0}
        </button>
        <button type="button" className="quiet-link" onClick={() => props.onJump('memory')}>
          记忆 {ov?.memoryCount ?? 0} 条
        </button>
        {ov?.dataDir && (
          <span className="db-kpi-hint">
            数据目录 <span className="db-mono">{ov.dataDir}</span>
          </span>
        )}
      </div>
      </details>
    </div>
  )
}
