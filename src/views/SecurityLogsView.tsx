import { useEffect, useState } from 'react'
import { Save } from 'lucide-react'
import { api, formatTime } from '../lib/api'
import type { AuditEntry, PolicyConfig } from '../lib/types'

export function SecurityLogsView(props: {
  policy: PolicyConfig | null
  logs: AuditEntry[]
  onRefresh: () => Promise<void>
  onToast: (msg: string, isError?: boolean) => void
}) {
  const [draft, setDraft] = useState<PolicyConfig | null>(props.policy)
  const [rootsText, setRootsText] = useState('')
  const [catFilter, setCatFilter] = useState('all')

  useEffect(() => {
    setDraft(props.policy)
    setRootsText((props.policy?.allowedWorkspaceRoots ?? []).join('\n'))
  }, [props.policy])

  const savePolicy = async () => {
    if (!draft) return
    const next: PolicyConfig = {
      ...draft,
      allowedWorkspaceRoots: rootsText.split(/[\r\n]+/).map((s) => s.trim()).filter(Boolean),
    }
    try {
      await api.updatePolicy(next)
      await props.onRefresh()
      props.onToast('安全与运行时策略已保存')
    } catch (err) {
      props.onToast(err instanceof Error ? err.message : String(err), true)
    }
  }

  const filteredLogs = props.logs.filter((l) => catFilter === 'all' || l.category === catFilter)

  return (
    <div className="db-col">
      {draft && (
        <div className="db-card">
          <div className="db-row-between">
            <strong>运行与安全策略</strong>
            <button className="db-btn db-btn-primary db-btn-sm" onClick={() => void savePolicy()}>
              <Save size={12} /> 保存策略
            </button>
          </div>
          <div className="db-form-grid">
            <details className="fold-panel" style={{ gridColumn: '1 / -1', order: 1 }}>
              <summary>高级设置 · 等待时间与协作限制</summary>
              <div className="db-form-grid">
                <div className="db-field">
                  <label className="db-label">流式节流间隔 (ms)</label>
                  <input className="db-input db-mono" type="number" value={draft.streamThrottleMs} onChange={(e) => setDraft({ ...draft, streamThrottleMs: Number(e.target.value) || 600 })} />
                </div>
                <div className="db-field">
                  <label className="db-label">审批等待超时 (秒)</label>
                  <input className="db-input db-mono" type="number" value={draft.approvalTimeoutSecs} onChange={(e) => setDraft({ ...draft, approvalTimeoutSecs: Number(e.target.value) || 120 })} />
                </div>
                <div className="db-field">
                  <label className="db-label">提问等待超时 (秒)</label>
                  <input className="db-input db-mono" type="number" value={draft.questionTimeoutSecs} onChange={(e) => setDraft({ ...draft, questionTimeoutSecs: Number(e.target.value) || 600 })} />
                </div>
                <div className="db-field">
                  <label className="db-label">助手间最多转交次数</label>
                  <input className="db-input db-mono" type="number" value={draft.maxBotHops} onChange={(e) => setDraft({ ...draft, maxBotHops: Number(e.target.value) || 3 })} />
                </div>
                <div className="db-field">
                  <label className="db-label">记忆索引字符上限</label>
                  <input className="db-input db-mono" type="number" value={draft.memoryIndexMaxChars} onChange={(e) => setDraft({ ...draft, memoryIndexMaxChars: Number(e.target.value) || 4000 })} />
                </div>
              </div>
            </details>
            <div className="db-field" style={{ gridColumn: '1 / -1' }}>
              <label className="db-label">允许免确认切换的工作区根目录（每行一个绝对路径）</label>
              <textarea className="db-textarea db-mono" style={{ minHeight: 72 }} value={rootsText} onChange={(e) => setRootsText(e.target.value)} placeholder="E:\projects" />
            </div>
            <label className="db-row" style={{ cursor: 'pointer' }}>
              <input type="checkbox" checked={draft.escapeCommandsEnabled} onChange={(e) => setDraft({ ...draft, escapeCommandsEnabled: e.target.checked })} />
              <span>启用快捷命令（/stop /reset /status）</span>
            </label>
          </div>
        </div>
      )}

      <details className="db-card fold-panel">
        <summary>查看审计日志</summary>
        <div className="db-row-between">
          <strong>按分类筛选</strong>
          <select className="db-select" style={{ width: 170 }} value={catFilter} onChange={(e) => setCatFilter(e.target.value)}>
            <option value="all">全部分类</option>
            <option value="dsh">dsh</option>
            <option value="wecom">wecom</option>
            <option value="translator">translator</option>
            <option value="routing">routing</option>
            <option value="timeline-user">timeline-user</option>
            <option value="timeline-control">timeline-control</option>
            <option value="timeline-dsh">timeline-dsh</option>
            <option value="timeline-summary">timeline-summary</option>
            <option value="session">对话设置</option>
            <option value="bot">bot</option>
            <option value="memory">memory</option>
            <option value="workspace">workspace</option>
            <option value="approval">approval</option>
            <option value="permission">permission</option>
            <option value="escape">escape</option>
          </select>
        </div>
        {filteredLogs.length === 0 ? (
          <div className="db-kpi-hint">暂无匹配日志</div>
        ) : (
          <div className="table-scroll" tabIndex={0}>
          <table className="db-table">
            <thead>
              <tr>
                <th>时间</th>
                <th>级别</th>
                <th>分类</th>
                <th>操作者</th>
                <th>摘要</th>
              </tr>
            </thead>
            <tbody>
              {filteredLogs.map((l, i) => (
                <tr key={i}>
                  <td className="db-mono" style={{ whiteSpace: 'nowrap' }}>{formatTime(l.ts)}</td>
                  <td>
                    <span className={`db-badge ${l.level === 'error' ? 'db-badge-red' : l.level === 'warn' ? 'db-badge-amber' : 'db-badge-blue'}`}>
                      {l.level}
                    </span>
                  </td>
                  <td className="db-mono">{l.category}</td>
                  <td className="db-mono">{l.actor}</td>
                  <td>{l.summary.length > 96 ? (
                    <details><summary>{l.summary.slice(0, 80)}…</summary><div className="log-full">{l.summary}</div></details>
                  ) : l.summary}</td>
                </tr>
              ))}
            </tbody>
          </table>
          </div>
        )}
      </details>
    </div>
  )
}
