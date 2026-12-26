// Own AI helper: an OpenAI-compatible endpoint chosen by the player (core command ai_chat adds the key).
// The model never installs anything by itself: it calls the tools below, and they use the same launcher commands as the UI.
import { createProfile, installDepItems, listProfiles, listVersions } from '../ipc/commands'
import { tauri } from '../ipc/tauri'

const core = <T>(cmd: string, args?: Record<string, unknown>): Promise<T> => {
  const T = tauri()
  return T ? T.core.invoke<T>(cmd, args) : Promise.reject(new Error('no tauri'))
}
export const aiSetKey = (key: string) => core<void>('ai_set_key', { key })
export const aiHasKey = () => core<boolean>('ai_has_key')

export interface AiCfg {
  baseUrl: string
  model: string
}
const CFG = 'ai-cfg'
const DEFAULT_CFG: AiCfg = { baseUrl: 'https://vibecode.moe/v1', model: 'gpt-6-luna' }
export const aiCfg = (): AiCfg => {
  try {
    return { ...DEFAULT_CFG, ...JSON.parse(localStorage.getItem(CFG) || '{}') }
  } catch {
    return DEFAULT_CFG
  }
}
export const saveAiCfg = (c: AiCfg) => {
  try {
    localStorage.setItem(CFG, JSON.stringify(c))
  } catch {}
}

export type AiMsg = {
  role: 'system' | 'user' | 'assistant' | 'tool'
  content: string | null
  tool_calls?: { id: string; type: 'function'; function: { name: string; arguments: string } }[]
  tool_call_id?: string
}

const SYSTEM = `Ты Милли, помощник по сборкам Minecraft в лаунчере. Отвечай по-русски, коротко.
Моды выбирай только из результатов search_mods: не придумывай project_id. Сначала create_build, потом install.
Версию игры и загрузчик (fabric, forge, neoforge, quilt) уточни, если игрок не назвал. Зависимости ставятся сами.
Версии Minecraft бывают новее твоих знаний (например 26.1, 26.2.1): не спорь с игроком, сверяйся с list_versions.`

const tool = (name: string, description: string, properties: Record<string, unknown>, required: string[]) => ({
  type: 'function',
  function: { name, description, parameters: { type: 'object', properties, required } },
})
const str = { type: 'string' }
const KINDS = { type: 'string', enum: ['mod', 'resourcepack', 'shader'] }

const TOOLS = [
  tool('list_builds', 'Сборки игрока', {}, []),
  tool('list_versions', 'Реальные версии Minecraft (новые первыми); prefix фильтрует, например "1.20"', { prefix: str }, []),
  tool('search_mods', 'Поиск на Modrinth', { query: str, mc_version: str, loader: str, kind: KINDS }, ['query', 'mc_version']),
  tool('create_build', 'Создать сборку', { name: str, mc_version: str, loader: str }, ['name', 'mc_version', 'loader']),
  tool('install', 'Поставить проекты в сборку (с зависимостями)', { build: str, kind: KINDS, project_ids: { type: 'array', items: str } }, ['build', 'project_ids']),
]

/** Modrinth facets: loader only filters mods, packs and shaders have none. */
export function facets(kind: string, mc: string, loader?: string): string[][] {
  const f = [[`project_type:${kind}`], [`versions:${mc}`]]
  if (kind === 'mod' && loader) f.push([`categories:${loader}`])
  return f
}

async function run(name: string, a: Record<string, string & string[]>): Promise<unknown> {
  if (name === 'list_builds') return (await listProfiles()).map((p) => ({ name: p.name, version: p.version, loader: p.loader }))
  if (name === 'list_versions') {
    const all = await listVersions()
    return all.filter((v) => !a.prefix || v.startsWith(a.prefix)).slice(0, 25)
  }
  if (name === 'search_mods') {
    const q = new URLSearchParams({ query: a.query, limit: '8', facets: JSON.stringify(facets(a.kind || 'mod', a.mc_version, a.loader)) })
    const r = await fetch('https://api.modrinth.com/v2/search?' + q)
    if (!r.ok) throw new Error('modrinth ' + r.status)
    const j = (await r.json()) as { hits: { project_id: string; title: string; description: string; downloads: number }[] }
    return j.hits.map(({ project_id, title, description, downloads }) => ({ project_id, title, description, downloads }))
  }
  if (name === 'create_build') {
    const p = await createProfile(a.name, a.mc_version, a.loader === 'fabric', a.loader, null)
    return { name: p.name }
  }
  if (name === 'install') {
    const items = a.project_ids.map((project_id) => ({ source: 'modrinth', project_id }))
    return installDepItems(a.build, a.kind || 'mod', items)
  }
  throw new Error('unknown tool ' + name)
}

/** The tool result goes back to the model as text; an error is a result too, so the model can fix its call. */
async function runTool(name: string, args: string): Promise<string> {
  try {
    return JSON.stringify(await run(name, JSON.parse(args || '{}')))
  } catch (e) {
    return JSON.stringify({ error: String(e) })
  }
}

export const TOOL_LABEL: Record<string, string> = {
  list_builds: 'Смотрю сборки…',
  list_versions: 'Сверяю версии…',
  search_mods: 'Ищу моды…',
  create_build: 'Создаю сборку…',
  install: 'Ставлю моды…',
}

const MAX_STEPS = 8

/** One user turn: the model may call tools several times before it answers. Returns the new messages. */
export async function aiTurn(history: AiMsg[], onTool: (name: string) => void = () => {}): Promise<AiMsg[]> {
  const { baseUrl, model } = aiCfg()
  const out: AiMsg[] = []
  for (let i = 0; i < MAX_STEPS; i++) {
    const res = await core<{ choices: { message: AiMsg }[] }>('ai_chat', {
      baseUrl,
      body: { model, messages: [{ role: 'system', content: SYSTEM }, ...history, ...out], tools: TOOLS },
    })
    const msg = res.choices[0].message
    out.push(msg)
    if (!msg.tool_calls?.length) return out
    for (const c of msg.tool_calls) {
      onTool(c.function.name)
      out.push({ role: 'tool', tool_call_id: c.id, content: await runTool(c.function.name, c.function.arguments) })
    }
  }
  out.push({ role: 'assistant', content: 'Слишком много шагов, остановилась. Напиши, что доделать.' })
  return out
}
