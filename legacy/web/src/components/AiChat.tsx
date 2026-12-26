import { useEffect, useRef, useState } from 'react'
import { TOOL_LABEL, aiCfg, aiHasKey, aiSetKey, aiTurn, saveAiCfg } from '../lib/ai'
import type { AiMsg } from '../lib/ai'
import '../styles/ai.css'

export function AiChat() {
  const [open, setOpen] = useState(false)
  const [cfg, setCfg] = useState(aiCfg)
  const [key, setKey] = useState('')
  const [hasKey, setHasKey] = useState(false)
  const [msgs, setMsgs] = useState<AiMsg[]>([])
  const [text, setText] = useState('')
  const [busy, setBusy] = useState('')
  const [err, setErr] = useState('')
  const end = useRef<HTMLDivElement>(null)

  useEffect(() => {
    void aiHasKey().then(setHasKey, () => {})
  }, [open])
  useEffect(() => end.current?.scrollIntoView({ block: 'end' }), [msgs, busy])

  const saveSettings = async () => {
    saveAiCfg(cfg)
    if (key) await aiSetKey(key)
    setKey('')
    setHasKey(await aiHasKey())
  }

  const send = async () => {
    const t = text.trim()
    if (!t || busy) return
    const history: AiMsg[] = [...msgs, { role: 'user', content: t }]
    setMsgs(history)
    setText('')
    setErr('')
    setBusy('Думаю…')
    try {
      const add = await aiTurn(history, (name) => setBusy(TOOL_LABEL[name] || name))
      setMsgs([...history, ...add])
    } catch (e) {
      setErr(String(e))
    } finally {
      setBusy('')
    }
  }

  return (
    <>
      <button className="ai-fab" aria-label="Милли" onClick={() => setOpen(!open)}>
        AI
      </button>
      {open && (
        <div className="ai-panel">
          <details className="ai-cfg" open={!hasKey}>
            <summary>Настройки {hasKey ? '' : '(нужен ключ)'}</summary>
            <input value={cfg.baseUrl} onChange={(e) => setCfg({ ...cfg, baseUrl: e.target.value })} placeholder="https://…/v1" />
            <input value={cfg.model} onChange={(e) => setCfg({ ...cfg, model: e.target.value })} placeholder="модель" />
            <input type="password" value={key} onChange={(e) => setKey(e.target.value)} placeholder={hasKey ? 'ключ сохранён, введи новый чтобы заменить' : 'API-ключ'} />
            <button className="btn sm primary" onClick={() => void saveSettings()}>
              Сохранить
            </button>
          </details>
          <div className="ai-log">
            {msgs
              .filter((m) => (m.role === 'user' || m.role === 'assistant') && m.content)
              .map((m, i) => (
                <div key={i} className={'ai-msg ' + m.role}>
                  {m.content}
                </div>
              ))}
            {busy && <div className="ai-msg assistant">{busy}</div>}
            {err && <div className="ai-msg err">{err}</div>}
            <div ref={end} />
          </div>
          <form
            className="ai-in"
            onSubmit={(e) => {
              e.preventDefault()
              void send()
            }}
          >
            <input value={text} onChange={(e) => setText(e.target.value)} placeholder="Собери сборку на 1.20.1 Fabric для FPS" />
            <button className="btn sm primary" disabled={!!busy}>
              ➤
            </button>
          </form>
        </div>
      )}
    </>
  )
}
