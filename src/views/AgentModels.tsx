import { useEffect, useState } from 'react'
import { Bot, Plus } from 'lucide-react'
import { agent, type Connection } from '../lib/agent'

const blank: Connection = {
  id: '',
  name: '',
  baseUrl: '',
  key: '',
  model: '',
  active: false,
  timeout: 45,
  tokens: 8192,
  budget: 24000,
  temperature: 0.2,
  stream: false,
  tools: true,
}
const presets = [
  ['DeepSeek', 'https://api.deepseek.com/v1'],
  ['OpenAI', 'https://api.openai.com/v1'],
  ['OpenRouter', 'https://openrouter.ai/api/v1'],
  ['通义千问', 'https://dashscope.aliyuncs.com/compatible-mode/v1'],
  ['Ollama', 'http://localhost:11434/v1'],
  ['LM Studio', 'http://localhost:1234/v1'],
]
export function AgentModels({ toast, rig }: { toast: (s: string, err?: boolean) => void; rig?: boolean }) {
  const [list, setList] = useState<Connection[]>([])
  const [draft, set] = useState<Connection>()
  const [busy, setBusy] = useState(false)
  const [headers, setHeaders] = useState('')
  const [clearKey, clear] = useState(false)
  const [replace, replaceHeaders] = useState(false)
  const [found, discover] = useState<string[]>([])
  const [result, show] = useState('')
  const [remove, askRemove] = useState('')
  const edit = (p?: Connection) => {
    set(p)
    setHeaders('')
    clear(false)
    replaceHeaders(false)
    discover([])
    show('')
    askRemove('')
  }
  useEffect(() => {
    void agent
      .models('list')
      .then(setList)
      .catch((e) => toast(String(e), true))
  }, [])
  const run = async (a: string, id?: string) => {
    if (busy) return
    setBusy(true)
    try {
      let input: object = { id }
      if (draft && !id) {
        const h: Record<string, string> = {}
        for (const line of headers.split('\n').filter((s) => s.trim())) {
          const i = line.indexOf(':')
          if (i <= 0) throw Error('请按每行一个 名称: 值 的格式填写请求头')
          h[line.slice(0, i).trim()] = line.slice(i + 1).trim()
        }
        input = { ...draft, headers: h, clearKey, replaceHeaders: replace || !!headers }
      }
      if (a === 'discover') {
        const ids = await agent.models<string[]>(a, input)
        discover(ids)
        show('发现 ' + ids.length + ' 个模型，点击模型 ID 输入框选择。')
      } else if (a === 'test') {
        const r = await agent.models<{ chat: boolean; stream: boolean; tools: boolean; error?: string }>(a, input)
        const label = (b: boolean) => (b ? '通过' : '未通过')
        show(
          '对话 ' +
            label(r.chat) +
            ' · 流式 ' +
            label(r.stream) +
            ' · 工具 ' +
            label(r.tools) +
            ' ' +
            (r.error || ''),
        )
      } else {
        setList(await agent.models(a, input))
        edit()
        if (a === 'save') toast('连接已保存。选择「设为主控」即可启用。')
      }
    } catch (e) {
      toast(String(e), true)
    } finally {
      setBusy(false)
    }
  }
  const field = (
    k: 'name' | 'baseUrl' | 'model' | 'key' | 'timeout' | 'budget' | 'tokens' | 'temperature',
    label: string,
    placeholder = '',
  ) => {
    if (!draft) return null
    const number = typeof draft[k] === 'number'
    return (
      <label>
        {label}
        <input
          type={number ? 'number' : k === 'key' ? 'password' : 'text'}
          autoComplete="off"
          step={k === 'temperature' ? 0.1 : 1}
          list={k === 'model' ? 'agent-found' : undefined}
          value={draft[k]}
          placeholder={placeholder}
          onChange={(e) => set({ ...draft, [k]: number ? Number(e.target.value) : e.target.value })}
        />
      </label>
    )
  }
  return (
    <section className="ag-settings">
      <div className="ag-row">
        <h2>
          <Bot size={22} /> 主控模型
        </h2>
        <button className="db-btn" onClick={() => edit(blank)}>
          <Plus size={14} />
          添加连接
        </button>
      </div>
      <p className="ag-muted">
        启用后，主控会将对话上下文、按需查询的项目和会话信息、验收报告及变更片段发给所选模型。停用后暂停主控对话。
      </p>
      {list.map((p) => (
        <div className="ag-connection" key={p.id}>
          <span>
            <strong>{p.name}</strong>
            <small>{p.model}</small>
          </span>
          <div className="ag-actions">
            {p.active ? (
              <button className="db-btn" disabled={busy} onClick={() => run('disable', p.id)}>
                正在使用 · 停用
              </button>
            ) : (
              <button className="db-btn" disabled={busy} onClick={() => run('activate', p.id)}>
                设为主控
              </button>
            )}
            <button className="db-btn" onClick={() => edit(p)}>
              编辑与测试
            </button>
            <button className="db-btn" disabled={busy} onClick={() => run('copy', p.id)}>
              复制
            </button>
            <button
              className="db-btn"
              disabled={busy}
              onClick={() => (remove === p.id ? run('delete', p.id) : askRemove(p.id))}
            >
              {remove === p.id ? '确认删除' : '删除'}
            </button>
          </div>
        </div>
      ))}
      {draft && (
        <div className="ag-form">
          <h3>{draft.id ? '编辑连接' : '新建 OpenAI 兼容连接'}</h3>
          <div className="ag-actions">
            {presets.map(([name, baseUrl]) => (
              <button
                className="db-btn"
                key={name}
                onClick={() => set({ ...draft, name, baseUrl, model: '', key: '' })}
              >
                {name}
              </button>
            ))}
          </div>
          {field('name', '连接名称')}
          {field('baseUrl', '接口地址', 'https://…/v1')}
          {field('key', 'API Key', draft.hasKey ? '已保存 · 地址不变时留空保留' : '本地连接可留空')}
          {draft.hasKey && (
            <label>
              <input type="checkbox" checked={clearKey} onChange={(e) => clear(e.target.checked)} /> 清除已保存的
              Key
            </label>
          )}
          <label>
            自定义请求头{draft.headerNames?.length ? ' · 已保存 ' + draft.headerNames.join('、') : ''}
            <textarea
              rows={2}
              placeholder="X-Client: dsh-bot"
              value={headers}
              onChange={(e) => setHeaders(e.target.value)}
            />
          </label>
          <label>
            <input type="checkbox" checked={replace} onChange={(e) => replaceHeaders(e.target.checked)} />{' '}
            清空原请求头（填写新值会全部替换）
          </label>
          <div className="ag-row">
            {field('model', '模型 ID', '输入或从列表中选择')}
            <button disabled={busy} className="db-btn" onClick={() => run('discover')}>
              发现模型
            </button>
          </div>
          <datalist id="agent-found">
            {found.map((x) => (
              <option value={x} key={x} />
            ))}
          </datalist>
          <div className="ag-grid">
            {field('timeout', '超时（秒）')}
            {field('budget', rig?'近期历史预算（字节）':'上下文预算（字符）')}
            {field('tokens', '最大输出 tokens')}
            {field('temperature', '温度')}
          </div>
          {!rig && <><label>
            <input
              type="checkbox"
              checked={draft.tools}
              onChange={(e) => set({ ...draft, tools: e.target.checked })}
            />{' '}
            优先原生工具调用，接口不支持时使用 JSON 协议
          </label>
          <label>
            <input
              type="checkbox"
              checked={draft.stream}
              onChange={(e) => set({ ...draft, stream: e.target.checked })}
            />{' '}
            JSON 对话使用流式接口
          </label></>}
          {result && <div role="status">{result}</div>}
          <div className="ag-actions">
            <button disabled={busy} className="db-btn db-btn-primary" onClick={() => run('save')}>
              保存连接
            </button>
            <button disabled={busy} className="db-btn" onClick={() => run('test')}>
              {busy ? '处理中…' : '测试能力'}
            </button>
            <button className="db-btn" disabled={busy} onClick={() => edit()}>
              取消
            </button>
          </div>
        </div>
      )}
    </section>
  )
}
