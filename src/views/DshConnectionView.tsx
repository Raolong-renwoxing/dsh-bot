import { useEffect, useState } from 'react'
import { Play, Square, Plug, Unplug, Copy, Sparkles, RefreshCw } from 'lucide-react'
import { api } from '../lib/api'
import type { DshConnectionConfig, DshStatusSnapshot, McpStatusSnapshot } from '../lib/types'

export function DshConnectionView(props: {
  dshStatus: DshStatusSnapshot | null
  mcpStatus: McpStatusSnapshot | null
  logs: string[]
  onRefresh: () => Promise<void>
  onToast: (msg: string, isError?: boolean) => void
}) {
  const [cfg, setCfg] = useState<DshConnectionConfig | null>(null)
  const [busy, setBusy] = useState(false)

  useEffect(() => {
    void api.getDshConfig().then(setCfg).catch(() => {})
  }, [])

  const saveCfg = async (patch?: Partial<DshConnectionConfig>) => {
    if (!cfg) return
    const next = { ...cfg, ...(patch ?? {}) }
    setCfg(next)
    try {
      await api.updateDshConfig(next)
      await props.onRefresh()
      props.onToast('DSH 连接配置已保存')
    } catch (err) {
      props.onToast(err instanceof Error ? err.message : String(err), true)
    }
  }

  const runAction = async (label: string, fn: () => Promise<unknown>) => {
    setBusy(true)
    try {
      await fn()
      await props.onRefresh()
      props.onToast(`${label}成功`)
    } catch (err) {
      props.onToast(`${label}失败：${err instanceof Error ? err.message : String(err)}`, true)
    } finally {
      setBusy(false)
    }
  }

  const copyText = (text: string, label: string) => {
    void navigator.clipboard.writeText(text).then(() => props.onToast(`已复制${label}`))
  }

  const st = props.dshStatus
  const mcp = props.mcpStatus

  return (
    <div className="db-col">
      <div className="db-card">
        <div className="db-row-between">
          <div className="db-row">
            <span className={`db-dot db-dot-${st?.state ?? 'disconnected'}`} />
            <div>
              <strong>DSH Web 引擎连接</strong>
              <div className="db-kpi-hint">
                {st?.detail || '尚未连接 DeepSeek Harness'}
                {st?.managedPid ? ` · PID ${st.managedPid}` : ''}
              </div>
            </div>
          </div>
          <span
            className={`db-badge ${
              st?.state === 'connected'
                ? 'db-badge-green'
                : st?.state === 'error'
                  ? 'db-badge-red'
                  : st?.state === 'starting' || st?.state === 'connecting'
                    ? 'db-badge-amber'
                    : ''
            }`}
          >
            {st?.state === 'connected'
              ? '已连接'
              : st?.state === 'starting'
                ? '启动中'
                : st?.state === 'connecting'
                  ? '连接中'
                  : st?.state === 'error'
                    ? '异常'
                    : '未连接'}
          </span>
        </div>

        {st?.lastError && <div className="db-alert db-alert-err">{st.lastError}</div>}

        {cfg && (
          <>
            <div className="db-row-between">
              <div className="db-segmented">
                <button
                  type="button"
                  className={`db-seg-btn ${cfg.mode === 'managed' ? 'is-active' : ''}`}
                  onClick={() => void saveCfg({ mode: 'managed' })}
                >
                  托管启动模式（推荐）
                </button>
                <button
                  type="button"
                  className={`db-seg-btn ${cfg.mode === 'external' ? 'is-active' : ''}`}
                  onClick={() => void saveCfg({ mode: 'external' })}
                >
                  接入已有 dsh web
                </button>
                <button
                  type="button"
                  className={`db-seg-btn ${cfg.mode === 'desktop-bridge' ? 'is-active' : ''}`}
                  onClick={() => void saveCfg({ mode: 'desktop-bridge' })}
                >
                  DSH Desktop 桥接
                </button>
              </div>
              <div className="db-row">
                {cfg.mode === 'managed' ? (
                  st?.managedRunning ? (
                    <button
                      className="db-btn db-btn-danger"
                      disabled={busy}
                      onClick={() => void runAction('停止托管 dsh web', () => api.stopManagedDsh())}
                    >
                      <Square size={13} /> 停止托管进程
                    </button>
                  ) : (
                    <button
                      className="db-btn db-btn-primary"
                      disabled={busy}
                      onClick={() =>
                        void runAction('启动托管 dsh web', async () => {
                          await api.updateDshConfig(cfg)
                          return api.startManagedDsh()
                        })
                      }
                    >
                      <Play size={13} /> 启动并自动连接
                    </button>
                  )
                ) : cfg.mode === 'desktop-bridge' ? (
                  st?.state === 'connected' ? (
                    <button
                      className="db-btn db-btn-danger"
                      disabled={busy}
                      onClick={() => void runAction('断开桥接', () => api.disconnectDsh())}
                    >
                      <Unplug size={13} /> 断开连接
                    </button>
                  ) : (
                    <button
                      className="db-btn"
                      disabled={busy}
                      onClick={() => void props.onRefresh()}
                    >
                      <RefreshCw size={13} /> 刷新状态
                    </button>
                  )
                ) : st?.state === 'connected' ? (
                  <button
                    className="db-btn db-btn-danger"
                    disabled={busy}
                    onClick={() => void runAction('断开连接', () => api.disconnectDsh())}
                  >
                    <Unplug size={13} /> 断开连接
                  </button>
                ) : (
                  <button
                    className="db-btn db-btn-primary"
                    disabled={busy}
                    onClick={() =>
                      void runAction('连接 dsh web', async () => {
                        await api.updateDshConfig(cfg)
                        return api.connectDsh(cfg.externalUrl, cfg.externalToken || undefined)
                      })
                    }
                  >
                    <Plug size={13} /> 立即连接
                  </button>
                )}
              </div>
            </div>

            {cfg.mode === 'managed' ? (
              <div className="db-form-grid">
                <div className="db-field">
                  <label className="db-label">dsh 可执行命令</label>
                  <input
                    className="db-input db-mono"
                    value={cfg.dshCommand}
                    onChange={(e) => setCfg({ ...cfg, dshCommand: e.target.value })}
                  />
                </div>
                <div className="db-field">
                  <label className="db-label">监听端口</label>
                  <input
                    className="db-input db-mono"
                    type="number"
                    value={cfg.managedPort}
                    onChange={(e) => setCfg({ ...cfg, managedPort: Number(e.target.value) || 3080 })}
                  />
                </div>
                <label className="db-row" style={{ cursor: 'pointer' }}>
                  <input
                    type="checkbox"
                    checked={cfg.autoStartManaged}
                    onChange={(e) => setCfg({ ...cfg, autoStartManaged: e.target.checked })}
                  />
                  <span>桌面端启动时自动拉起 dsh web</span>
                </label>
                <label className="db-row" style={{ cursor: 'pointer' }}>
                  <input
                    type="checkbox"
                    checked={cfg.minimizeToTray}
                    onChange={(e) => setCfg({ ...cfg, minimizeToTray: e.target.checked })}
                  />
                  <span>关闭窗口时最小化到系统托盘常驻</span>
                </label>
              </div>
            ) : cfg.mode === 'desktop-bridge' ? (
              <div className="db-col">
                <div className="db-alert">
                  通过 Cordis 桥接插件连接正在运行的 <strong>DeepSeek Harness Desktop</strong>，企微配置、Bot 人设和记忆保存在本机。
                </div>
                <div className="db-form-grid">
                  <div className="db-field" style={{ gridColumn: '1 / -1' }}>
                    <label className="db-label">桥接 WebSocket 地址（插件会自动读取 Token 并重连）</label>
                    <div className="db-row">
                      <input
                        className="db-input db-mono"
                        readOnly
                        value={`ws://127.0.0.1:${mcp?.port ?? 3091}/bridge`}
                      />
                      <button
                        className="db-btn db-btn-sm"
                        onClick={() => copyText(`ws://127.0.0.1:${mcp?.port ?? 3091}/bridge`, '桥接地址')}
                      >
                        <Copy size={13} />
                      </button>
                    </div>
                  </div>
                  <div className="db-field" style={{ gridColumn: '1 / -1' }}>
                    <label className="db-label">1. 在 DSH Desktop 中安装薄桥接插件（左侧「插件」→「添加插件」粘贴此本地路径）</label>
                    <div className="db-row">
                      <input
                        className="db-input db-mono"
                        readOnly
                        value="<repo-path>\packages\dsh-desktop-bridge"
                      />
                      <button
                        className="db-btn db-btn-sm"
                        onClick={() =>
                          copyText(
                            '<repo-path>\\packages\\dsh-desktop-bridge',
                            '插件本地路径',
                          )
                        }
                      >
                        <Copy size={13} />
                      </button>
                    </div>
                  </div>
                  <div className="db-kpi-hint" style={{ gridColumn: '1 / -1' }}>
                    2. 如 DSH Desktop 中仍装有旧版 <code>dsh-bot</code> 插件，请先卸载/禁用，避免两个企微客户端互相踢下线。<br />
                    3. 安装完成后点击「立即启用」（必要时重启 DSH Desktop），插件会自动连入本应用并同步全部工作区、会话与审批流。<br />
                    <span style={{ opacity: 0.8 }}>提示：<code>desktop</code> profile 由 Electron 独占管理，不支持通过 <code>dsh plugin --profile desktop</code> 命令行修改。</span>
                  </div>
                  <label className="db-row" style={{ cursor: 'pointer' }}>
                    <input
                      type="checkbox"
                      checked={cfg.autoRegisterMcp}
                      onChange={(e) => setCfg({ ...cfg, autoRegisterMcp: e.target.checked })}
                    />
                    <span>桥接成功后自动注入内置 MCP 工具服务</span>
                  </label>
                  <label className="db-row" style={{ cursor: 'pointer' }}>
                    <input
                      type="checkbox"
                      checked={cfg.minimizeToTray}
                      onChange={(e) => setCfg({ ...cfg, minimizeToTray: e.target.checked })}
                    />
                    <span>关闭窗口时最小化到系统托盘常驻</span>
                  </label>
                </div>
              </div>
            ) : (
              <div className="db-form-grid">
                <div className="db-field" style={{ gridColumn: '1 / -1' }}>
                  <label className="db-label">DSH Web 地址（可直接粘贴带 ?token= 的完整启动链接）</label>
                  <input
                    className="db-input db-mono"
                    value={cfg.externalUrl}
                    onChange={(e) => setCfg({ ...cfg, externalUrl: e.target.value })}
                    placeholder="http://127.0.0.1:3080/?token=..."
                  />
                </div>
                <div className="db-field" style={{ gridColumn: '1 / -1' }}>
                  <label className="db-label">启动 Token（如上方链接已含 token 参数可留空）</label>
                  <input
                    className="db-input db-mono"
                    type="password"
                    value={cfg.externalToken}
                    onChange={(e) => setCfg({ ...cfg, externalToken: e.target.value })}
                    placeholder="粘贴 dsh web 启动输出中的 token"
                  />
                </div>
                <label className="db-row" style={{ cursor: 'pointer' }}>
                  <input
                    type="checkbox"
                    checked={cfg.autoRegisterMcp}
                    onChange={(e) => setCfg({ ...cfg, autoRegisterMcp: e.target.checked })}
                  />
                  <span>连接成功后自动注入内置 MCP 工具服务</span>
                </label>
              </div>
            )}

            <div className="db-row" style={{ justifyContent: 'flex-end' }}>
              <button className="db-btn" onClick={() => void saveCfg()}>保存连接设置</button>
            </div>
          </>
        )}
      </div>

      <details className="fold-panel">
        <summary>高级设置与运行日志</summary>
        <div className="db-col">
      <div className="db-card">
        <div className="db-row-between">
          <div className="db-row">
            <span className={`db-dot ${mcp?.running ? 'db-dot-connected' : 'db-dot-disconnected'}`} />
            <div>
              <strong>内置 MCP 服务（Streamable HTTP）</strong>
              <div className="db-kpi-hint">无需给 DSH 安装插件：自动向模型暴露 28 个控制、记忆、定时任务与协作工具</div>
            </div>
          </div>
          <div className="db-row">
            <span className={`db-badge ${mcp?.registeredInDsh ? 'db-badge-green' : 'db-badge-amber'}`}>
              {mcp?.registeredInDsh ? '已注入 DSH' : '待注入'}
            </span>
            <button
              className="db-btn db-btn-sm"
              disabled={busy || st?.state !== 'connected' || !mcp?.running}
              onClick={() => void runAction('注入 MCP 到 DSH', () => api.registerMcpInDsh())}
            >
              <Sparkles size={13} /> 一键注入 MCP
            </button>
          </div>
        </div>
        {mcp && (
          <div className="db-form-grid">
            <div className="db-field">
              <label className="db-label">MCP Endpoint URL</label>
              <div className="db-row">
                <input className="db-input db-mono" readOnly value={mcp.url} />
                <button className="db-btn db-btn-sm" onClick={() => copyText(mcp.url, 'MCP URL')}>
                  <Copy size={13} />
                </button>
              </div>
            </div>
            <div className="db-field">
              <label className="db-label">Bearer Token</label>
              <div className="db-row">
                <input className="db-input db-mono" type="password" readOnly value={mcp.token} />
                <button className="db-btn db-btn-sm" onClick={() => copyText(mcp.token, 'MCP Token')}>
                  <Copy size={13} />
                </button>
              </div>
            </div>
          </div>
        )}
      </div>

      {/* Managed Process Logs */}
      <div className="db-card">
        <div className="db-row-between">
          <strong>托管 DSH 进程实时日志</strong>
          <button className="db-btn db-btn-sm" onClick={() => void props.onRefresh()}>
            <RefreshCw size={12} /> 刷新
          </button>
        </div>
        <div className="db-log-box">
          {props.logs.length > 0 ? props.logs.join('\n') : '（暂无日志输出。点击「启动并自动连接」启动托管 dsh web 后日志将实时显示在这里）'}
        </div>
      </div>
        </div>
      </details>
    </div>
  )
}
