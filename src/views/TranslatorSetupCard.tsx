import { useEffect, useRef, useState } from 'react'
import { CheckCircle2, ChevronDown, KeyRound, Loader2, Sparkles, TriangleAlert } from 'lucide-react'
import { api } from '../lib/api'
import type {
  TranslatorConfigInput,
  TranslatorConfigView,
  TranslatorTestResult,
} from '../lib/types'

interface ProviderPreset {
  id: string
  label: string
  hint: string
  baseUrl: string
  model: string
}

const PROVIDER_PRESETS: ProviderPreset[] = [
  {
    id: 'deepseek',
    label: 'DeepSeek',
    hint: '国内直连，便宜',
    baseUrl: 'https://api.deepseek.com/v1',
    model: 'deepseek-chat',
  },
  {
    id: 'qwen',
    label: '通义千问',
    hint: '阿里云百炼',
    baseUrl: 'https://dashscope.aliyuncs.com/compatible-mode/v1',
    model: 'qwen-turbo',
  },
  {
    id: 'openai',
    label: 'OpenAI',
    hint: '官方接口',
    baseUrl: 'https://api.openai.com/v1',
    model: 'gpt-4o-mini',
  },
  {
    id: 'openrouter',
    label: 'OpenRouter',
    hint: '一个 Key 用多家模型',
    baseUrl: 'https://openrouter.ai/api/v1',
    model: 'openai/gpt-4o-mini',
  },
  {
    id: 'custom',
    label: '自定义',
    hint: '自己填地址和模型',
    baseUrl: '',
    model: '',
  },
]

/** Human label for a stored provider value; unknown values fall back to 自定义. */
export function translatorProviderLabel(provider: string): string {
  const preset = matchPreset(provider)
  return preset ? preset.label : provider || '自定义'
}

function matchPreset(provider: string): ProviderPreset | undefined {
  const value = provider.trim().toLowerCase()
  return PROVIDER_PRESETS.find(
    (p) => p.id === value || p.label.toLowerCase() === value,
  )
}

function signatureOf(config: TranslatorConfigView): string {
  return JSON.stringify([
    config.enabled,
    config.provider,
    config.baseUrl,
    config.model,
    config.hasApiKey,
    config.maskedApiKey,
    config.timeoutMs,
    config.polishOutput,
    config.minConfidence,
  ])
}

function describeTest(result: TranslatorTestResult, afterSave: boolean): string {
  if (result.ok) {
    const parts = ['连接正常']
    if (result.model) parts.push(`${result.model} 已响应`)
    if (typeof result.latencyMs === 'number') parts.push(`用时 ${result.latencyMs} 毫秒`)
    return `${parts.join('，')}。${afterSave ? '理解模型已经能用了。' : '可以保存了。'}`
  }
  const reason = (result.message?.trim() || '服务没有响应').replace(/^没连通[：:]\s*/, '')
  return `没连通：${reason}。检查一下 Key 是否粘贴完整、网络能否访问这个服务，再试一次。`
}

type Notice = { kind: 'ok' | 'err' | 'info'; text: string }

export function TranslatorSetupCard(props: {
  config: TranslatorConfigView | null
  loadError: string | null
  onSaved: (config: TranslatorConfigView) => void
  onRetryLoad: () => void
  onToast: (msg: string, isError?: boolean) => void
}) {
  const { config, loadError } = props

  const [enabled, setEnabled] = useState(true)
  const [provider, setProvider] = useState('deepseek')
  const [baseUrl, setBaseUrl] = useState('https://api.deepseek.com/v1')
  const [model, setModel] = useState('deepseek-chat')
  const [apiKeyInput, setApiKeyInput] = useState('')
  const [clearKey, setClearKey] = useState(false)
  const [timeoutMs, setTimeoutMs] = useState(6000)
  const [polishOutput, setPolishOutput] = useState(true)
  const [minConfidence, setMinConfidence] = useState(0.72)
  const [advancedOpen, setAdvancedOpen] = useState(false)
  const [saving, setSaving] = useState(false)
  const [testing, setTesting] = useState(false)
  const [notice, setNotice] = useState<Notice | null>(null)

  // Refreshes arrive on every state change; only re-sync the form when the
  // saved config actually changed and the user has no unsaved edits.
  const dirtyRef = useRef(false)
  const lastSignatureRef = useRef<string | null>(null)
  const touch = () => {
    dirtyRef.current = true
  }

  const applyConfig = (cfg: TranslatorConfigView) => {
    // First run (nothing saved yet): preselect a preset and default to
    // enabled, so the user usually only pastes a key — 配好即启用.
    const firstRun = !cfg.provider && !cfg.hasApiKey && !cfg.baseUrl && !cfg.model
    setEnabled(firstRun ? true : cfg.enabled)
    setProvider(firstRun ? 'deepseek' : matchPreset(cfg.provider)?.id ?? 'custom')
    setBaseUrl(firstRun ? 'https://api.deepseek.com/v1' : cfg.baseUrl)
    setModel(firstRun ? 'deepseek-chat' : cfg.model)
    setApiKeyInput('')
    setClearKey(false)
    setTimeoutMs(cfg.timeoutMs)
    setPolishOutput(cfg.polishOutput)
    setMinConfidence(cfg.minConfidence)
  }

  useEffect(() => {
    if (!config) return
    const signature = signatureOf(config)
    if (signature === lastSignatureRef.current) return
    lastSignatureRef.current = signature
    if (dirtyRef.current) return
    applyConfig(config)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [config])

  const hasSavedKey = config?.hasApiKey ?? false
  const maskedApiKey = config?.maskedApiKey ?? ''
  const busy = saving || testing
  const ready = enabled && (hasSavedKey || apiKeyInput.trim().length > 0) && !clearKey

  const pickProvider = (preset: ProviderPreset) => {
    if (preset.id === provider) return
    touch()
    setProvider(preset.id)
    if (preset.id === 'custom') {
      // Keep whatever address/model is already there so it can be tweaked.
      setAdvancedOpen(true)
    } else {
      setBaseUrl(preset.baseUrl)
      setModel(preset.model)
    }
    setNotice(null)
  }

  const buildInput = (): TranslatorConfigInput | null => {
    if (!baseUrl.trim() || !model.trim()) {
      setNotice({
        kind: 'err',
        text: '还差接口地址和模型名。选一个上面的服务会自动填好，或者在高级选项里手动填。',
      })
      setAdvancedOpen(true)
      return null
    }
    const key = apiKeyInput.trim()
    return {
      enabled,
      provider,
      baseUrl: baseUrl.trim(),
      model: model.trim(),
      ...(key ? { apiKey: key } : {}),
      ...(clearKey && !key ? { clearApiKey: true } : {}),
      timeoutMs: Math.min(30000, Math.max(500, Math.round(timeoutMs) || 6000)),
      polishOutput,
      minConfidence: Math.min(1, Math.max(0, minConfidence)),
    }
  }

  const runTest = async (input: TranslatorConfigInput, afterSave: boolean) => {
    setTesting(true)
    try {
      const result = await api.testTranslatorConfig(input)
      setNotice({ kind: result.ok ? 'ok' : 'err', text: describeTest(result, afterSave) })
      return result.ok
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err)
      setNotice({
        kind: 'err',
        text: `没连通：${message}。检查一下 Key 是否粘贴完整、网络能否访问这个服务，再试一次。`,
      })
      return false
    } finally {
      setTesting(false)
    }
  }

  const handleTest = async () => {
    const input = buildInput()
    if (!input) return
    if (!input.apiKey && (!hasSavedKey || clearKey)) {
      setNotice({ kind: 'err', text: '先粘贴一个 API Key，再测试连接。' })
      return
    }
    setNotice(null)
    await runTest(input, false)
  }

  const handleSave = async () => {
    const input = buildInput()
    if (!input) return
    setSaving(true)
    setNotice(null)
    try {
      const saved = await api.updateTranslatorConfig(input)
      dirtyRef.current = false
      lastSignatureRef.current = signatureOf(saved)
      applyConfig(saved)
      props.onSaved(saved)
      props.onToast('理解模型配置已保存')
      if (!saved.enabled) {
        setNotice({
          kind: 'info',
          text: '已保存。理解模型处于关闭状态，企微消息会原样转发给执行器。',
        })
      } else if (!saved.hasApiKey) {
        setNotice({
          kind: 'info',
          text: '已保存，但还没有 API Key。粘贴一个 Key 保存后，理解模型就能启用了。',
        })
      } else {
        // One automatic connection test right after saving, using the saved key.
        await runTest(
          {
            enabled: saved.enabled,
            provider: saved.provider,
            baseUrl: saved.baseUrl,
            model: saved.model,
            timeoutMs: saved.timeoutMs,
            polishOutput: saved.polishOutput,
            minConfidence: saved.minConfidence,
          },
          true,
        )
      }
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err)
      setNotice({ kind: 'err', text: `保存失败：${message}` })
    } finally {
      setSaving(false)
    }
  }

  const statusBadge = loadError && !config
    ? { className: 'db-badge db-badge-red', text: '读取失败' }
    : !enabled
      ? { className: 'db-badge', text: '已关闭' }
      : ready
        ? { className: 'db-badge db-badge-green', text: '已就绪' }
        : { className: 'db-badge db-badge-amber', text: '还差一个 Key' }

  return (
    <section id="translator-setup" className="db-card translator-card">
      <div className="db-row-between">
        <div className="db-row" style={{ alignItems: 'flex-start' }}>
          <span className="setup-step-icon is-pending">
            <Sparkles size={17} />
          </span>
          <div>
            <div className="translator-title">理解模型</div>
            <div className="db-kpi-hint">
              把你在企微里说的人话，翻译成执行器听得懂的指令；执行结果再说回人话发给你。
              选一个服务、粘贴 Key 就能用。
            </div>
          </div>
        </div>
        <span className={statusBadge.className}>{statusBadge.text}</span>
      </div>

      {loadError && !config && (
        <div className="db-alert db-alert-err db-row-between">
          <span>已保存的配置没读出来（{loadError}）。可以重新读取，或者直接在下面重新配置保存。</span>
          <button type="button" className="db-btn db-btn-sm" onClick={props.onRetryLoad}>
            重新读取
          </button>
        </div>
      )}

      <label className="translator-toggle">
        <input
          type="checkbox"
          checked={enabled}
          onChange={(e) => {
            touch()
            setEnabled(e.target.checked)
          }}
        />
        <span>
          <strong>启用理解模型</strong>
          <span className="db-kpi-hint" style={{ display: 'block' }}>
            关掉后，企微消息会原样转发给执行器，不做理解和润色。
          </span>
        </span>
      </label>

      <div>
        <div className="db-label" style={{ marginBottom: 7 }}>用哪家的模型</div>
        <div className="translator-providers">
          {PROVIDER_PRESETS.map((preset) => (
            <button
              key={preset.id}
              type="button"
              aria-pressed={provider === preset.id}
              className={`translator-provider ${provider === preset.id ? 'is-selected' : ''}`}
              onClick={() => pickProvider(preset)}
            >
              <span className="translator-provider-label">{preset.label}</span>
              <span className="translator-provider-hint">{preset.hint}</span>
            </button>
          ))}
        </div>
      </div>

      <div className="db-field">
        <label className="db-label" htmlFor="translator-api-key">
          <span className="db-row" style={{ gap: 5 }}>
            <KeyRound size={12} /> API Key
          </span>
        </label>
        <input
          id="translator-api-key"
          className="db-input"
          type="password"
          autoComplete="off"
          value={apiKeyInput}
          placeholder={
            hasSavedKey && !clearKey
              ? `已配置 ${maskedApiKey || '••••'}，留空表示不修改`
              : '粘贴你的 API Key'
          }
          onChange={(e) => {
            touch()
            setApiKeyInput(e.target.value)
            if (e.target.value.trim()) setClearKey(false)
          }}
        />
        <div className="db-row-between">
          <span className="db-kpi-hint">
            {clearKey
              ? '保存后将清除已保存的 Key。'
              : hasSavedKey
                ? `已保存 ${maskedApiKey || '一个 Key'}，完整值不会回显；想换一个就直接粘贴新的。`
                : '地址和模型已按所选服务填好，通常只需要粘贴 Key。'}
          </span>
          {hasSavedKey && !clearKey && (
            <button
              type="button"
              className="quiet-link"
              onClick={() => {
                touch()
                setClearKey(true)
                setApiKeyInput('')
              }}
            >
              清除已保存的 Key
            </button>
          )}
          {clearKey && (
            <button
              type="button"
              className="quiet-link"
              onClick={() => {
                touch()
                setClearKey(false)
              }}
            >
              撤销清除
            </button>
          )}
        </div>
      </div>

      {notice && (
        <div
          className={`db-alert ${
            notice.kind === 'ok'
              ? 'db-alert-ok'
              : notice.kind === 'err'
                ? 'db-alert-err'
                : ''
          } db-row`}
          style={{ alignItems: 'flex-start' }}
        >
          {notice.kind === 'ok' ? (
            <CheckCircle2 size={15} style={{ flexShrink: 0, marginTop: 1 }} />
          ) : notice.kind === 'err' ? (
            <TriangleAlert size={15} style={{ flexShrink: 0, marginTop: 1 }} />
          ) : null}
          <span>{notice.text}</span>
        </div>
      )}

      <div className="db-row-between">
        <div className="db-row">
          <button
            type="button"
            className="db-btn db-btn-primary"
            disabled={busy}
            onClick={() => void handleSave()}
          >
            {saving && <Loader2 size={13} className="db-spin" />}
            保存配置
          </button>
          <button
            type="button"
            className="db-btn"
            disabled={busy}
            onClick={() => void handleTest()}
          >
            {testing && <Loader2 size={13} className="db-spin" />}
            测试连接
          </button>
        </div>
        <span className="db-kpi-hint">保存后会自动测一次；单独测试不会保存当前修改。</span>
      </div>

      <div>
        <button
          type="button"
          className="quiet-link"
          aria-expanded={advancedOpen}
          onClick={() => setAdvancedOpen((v) => !v)}
        >
          高级选项
          <ChevronDown
            size={13}
            style={{
              transform: advancedOpen ? 'rotate(180deg)' : undefined,
              transition: 'transform 0.15s',
            }}
          />
        </button>
        {advancedOpen && (
          <div className="translator-advanced">
            <div className="db-form-grid">
              <div className="db-field">
                <label className="db-label" htmlFor="translator-base-url">接口地址</label>
                <input
                  id="translator-base-url"
                  className="db-input db-mono"
                  value={baseUrl}
                  placeholder="https://…/v1"
                  onChange={(e) => {
                    touch()
                    setBaseUrl(e.target.value)
                  }}
                />
              </div>
              <div className="db-field">
                <label className="db-label" htmlFor="translator-model">模型名</label>
                <input
                  id="translator-model"
                  className="db-input db-mono"
                  value={model}
                  placeholder="模型名"
                  onChange={(e) => {
                    touch()
                    setModel(e.target.value)
                  }}
                />
              </div>
              <div className="db-field">
                <label className="db-label" htmlFor="translator-timeout">超时（毫秒）</label>
                <input
                  id="translator-timeout"
                  className="db-input"
                  type="number"
                  min={500}
                  max={30000}
                  step={500}
                  value={timeoutMs}
                  onChange={(e) => {
                    touch()
                    setTimeoutMs(Number(e.target.value))
                  }}
                />
                <span className="db-kpi-hint">等模型回复的最长时间（500～30000 毫秒），默认 6000。</span>
              </div>
              <div className="db-field">
                <label className="db-label" htmlFor="translator-confidence">置信度门槛</label>
                <input
                  id="translator-confidence"
                  className="db-input"
                  type="number"
                  min={0}
                  max={1}
                  step={0.05}
                  value={minConfidence}
                  onChange={(e) => {
                    touch()
                    setMinConfidence(Number(e.target.value))
                  }}
                />
                <span className="db-kpi-hint">把握低于这个值时，先向你确认再执行。</span>
              </div>
            </div>
            <label className="translator-toggle">
              <input
                type="checkbox"
                checked={polishOutput}
                onChange={(e) => {
                  touch()
                  setPolishOutput(e.target.checked)
                }}
              />
              <span>
                <strong>润色执行结果</strong>
                <span className="db-kpi-hint" style={{ display: 'block' }}>
                  把执行器的输出整理成人话，再发回企微。
                </span>
              </span>
            </label>
          </div>
        )}
      </div>
    </section>
  )
}
