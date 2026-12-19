import { QrCode, Bot, Plug, ShieldAlert, ArrowRight } from 'lucide-react'
import { formatTime } from '../lib/api'
import type { AppOverview } from '../lib/types'

export function OverviewView(props: {
  overview: AppOverview | null
  onJump: (tab: string) => void
  onOpenQr: () => void
  onNewBot: () => void
}) {
  const ov = props.overview
  const wecomOnline = ov?.channels.filter((c) => c.state === 'connected').length ?? 0
  const wecomTotal = ov?.channels.length ?? 0

  return (
    <div className="db-col">
      <div className="db-grid-kpi">
        <div className="db-card" style={{ cursor: 'pointer' }} onClick={() => props.onJump('dsh')}>
          <div className="db-row-between">
            <span className="db-kpi-label">DSH 引擎</span>
            <span className={`db-dot db-dot-${ov?.dsh.state ?? 'disconnected'}`} />
          </div>
          <div className="db-kpi-value" style={{ fontSize: 19 }}>
            {ov?.dsh.state === 'connected'
              ? '已连接'
              : ov?.dsh.state === 'starting'
                ? '启动中'
                : ov?.dsh.state === 'connecting'
                  ? '连接中'
                  : '未连接'}
          </div>
          <div className="db-kpi-hint">
            {ov?.dsh.mode === 'managed' ? '托管模式' : '外部接入'} · {ov?.dsh.baseUrl || ov?.dsh.detail || '点击配置连接'}
          </div>
        </div>

        <div className="db-card" style={{ cursor: 'pointer' }} onClick={() => props.onJump('wecom')}>
          <div className="db-kpi-label">企业微信通道</div>
          <div className="db-kpi-value">{wecomOnline} / {wecomTotal}</div>
          <div className="db-kpi-hint">长连接在线数（原生 Rust WS 引擎）</div>
        </div>

        <div className="db-card" style={{ cursor: 'pointer' }} onClick={() => props.onJump('bots')}>
          <div className="db-kpi-label">团队 Bot</div>
          <div className="db-kpi-value">{ov?.botsCount ?? 0}</div>
          <div className="db-kpi-hint">独立 SOUL.md、模型与工具组策略</div>
        </div>

        <div className="db-card" style={{ cursor: 'pointer' }} onClick={() => props.onJump('memory')}>
          <div className="db-kpi-label">分层记忆文件</div>
          <div className="db-kpi-value">{ov?.memoryCount ?? 0}</div>
          <div className="db-kpi-hint">可读 Markdown（TEAM / Bot / Topics / Chat）</div>
        </div>

        <div className="db-card" style={{ cursor: 'pointer' }} onClick={() => props.onJump('schedules')}>
          <div className="db-kpi-label">定时任务</div>
          <div className="db-kpi-value">{ov?.activeSchedulesCount ?? 0} / {ov?.schedulesCount ?? 0}</div>
          <div className="db-kpi-hint">运行中 / 总计（到期自动推企微）</div>
        </div>
      </div>

      <div className="db-card">
        <div className="db-row-between">
          <strong>快捷操作</strong>
          <span className="db-kpi-hint">数据目录：<span className="db-mono">{ov?.dataDir ?? '—'}</span></span>
        </div>
        <div className="db-row" style={{ flexWrap: 'wrap' }}>
          <button className="db-btn db-btn-primary" onClick={() => props.onJump('dsh')}>
            <Plug size={14} /> 管理 DSH 连接
          </button>
          <button className="db-btn" onClick={props.onOpenQr}>
            <QrCode size={14} /> 扫码创建企微机器人
          </button>
          <button className="db-btn" onClick={props.onNewBot}>
            <Bot size={14} /> 新建成员 Bot
          </button>
          <button className="db-btn" onClick={() => props.onJump('security')}>
            <ShieldAlert size={14} /> 安全策略与审计
          </button>
        </div>
      </div>

      {ov && ov.pendingApprovals.length > 0 && (
        <div className="db-card" style={{ borderColor: 'rgba(245, 158, 11, 0.45)' }}>
          <div className="db-row-between">
            <strong>待处理审批（{ov.pendingApprovals.length}）</strong>
            <span className="db-badge db-badge-amber">请在企业微信卡片或回复中确认</span>
          </div>
          {ov.pendingApprovals.map((a) => (
            <div key={a.id} className="db-alert db-alert-warn">
              <strong>{a.title}</strong> — {a.reason}
              <span className="db-kpi-hint" style={{ marginLeft: 8 }}>{formatTime(a.createdAt)}</span>
            </div>
          ))}
        </div>
      )}

      <div className="db-card">
        <div className="db-row-between">
          <strong>最近动态</strong>
          <button className="db-btn db-btn-sm" onClick={() => props.onJump('security')}>
            查看全部 <ArrowRight size={12} />
          </button>
        </div>
        {!ov?.recentAudit?.length ? (
          <div className="db-kpi-hint">暂无审计记录</div>
        ) : (
          <table className="db-table">
            <thead>
              <tr>
                <th>时间</th>
                <th>级别</th>
                <th>分类</th>
                <th>内容</th>
              </tr>
            </thead>
            <tbody>
              {ov.recentAudit.slice(0, 8).map((item, i) => (
                <tr key={i}>
                  <td className="db-mono" style={{ whiteSpace: 'nowrap' }}>{formatTime(item.ts)}</td>
                  <td>
                    <span className={`db-badge ${item.level === 'error' ? 'db-badge-red' : item.level === 'warn' ? 'db-badge-amber' : 'db-badge-blue'}`}>
                      {item.level}
                    </span>
                  </td>
                  <td className="db-mono">{item.category}</td>
                  <td>{item.summary}</td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
    </div>
  )
}
