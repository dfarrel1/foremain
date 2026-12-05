import { atom, read, update } from 'claude-code'
import type { Register } from 'claude-code'

import type { Art, Card, Mode, Step } from '../types'

// foremain-lens: a timed step log and the fun card rotation for a Claude Code session. Every rule
// (labels, durations, card faces, the deal and the odds, flashcard withholding) runs in
// foremain.wasm, the same code `foremain fun` and the phone page use; this file only moves
// events and files in and out. It makes no model calls.
//   watch (default): a ✓/✗ row per tool call with its time, and a live timer for long steps.
//   off: nothing.
// Cards come from the same packs and switch as `foremain fun`: $FUN_PACKS, ~/.config/fun/packs,
// the packs shipped with this plugin, and ~/.config/fun/off.

const cards = atom({ plugin: 'foremain-lens', key: 'cards' } as const, [] as Card[])
const modeAtom = atom({ plugin: 'foremain-lens', key: 'mode' } as const, 'watch' as Mode)

const ART_EVERY_MS = 15 * 60_000 // at most one fun card per this interval
const DECKS = ['mind', 'custom', 'card'] as const
const TIERS = ['classic', 'deep-cut', 'unusual', 'mild', 'spicy', 'scorching'] // mildest first, as foremain-core
const DEFAULT_WEIGHTS: Record<string, number> = { mind: 4, custom: 1, card: 1 }

// ---- foremain.wasm: JSON in, JSON out --------------------------------------------------------

type Exports = {
  memory: WebAssembly.Memory
  alloc: (len: number) => number
  free: (ptr: number, len: number) => void
  foremain_call: (op: number, ptr: number, len: number) => number
}
let wasm: Exports | null = null
const OP = { label: 20, dur: 22, cut: 24, clip: 25, breakCard: 11 } as const

async function load($: any): Promise<Exports> {
  if (!wasm) {
    const module = await $.wasm.compile('../foremain.wasm')
    wasm = new WebAssembly.Instance(module, {}).exports as unknown as Exports
  }
  return wasm
}

function call(op: number, req: unknown): any {
  const w = wasm
  if (!w) throw new Error('foremain.wasm is not loaded')
  const body = new TextEncoder().encode(JSON.stringify(req))
  const p = w.alloc(body.length)
  new Uint8Array(w.memory.buffer, p, body.length).set(body)
  const r = w.foremain_call(op, p, body.length)
  w.free(p, body.length)
  const len = new DataView(w.memory.buffer).getUint32(r, true)
  const text = new TextDecoder().decode(new Uint8Array(w.memory.buffer, r + 4, len))
  w.free(r, 4 + len)
  const out = JSON.parse(text)
  if (out && typeof out === 'object' && typeof out.error === 'string' && Object.keys(out).length === 1) throw new Error(out.error)
  return out
}

const label = (tool: string, event: unknown): string => call(OP.label, { tool, event }).label
const dur = (ms: number): string => call(OP.dur, { ms }).text
const clip = (text: string, n: number): string => call(OP.clip, { text, n }).text
const cut = (text: string, width: number): string => call(OP.cut, { text, width }).text

// ---- module state (resets on reload; the mode and the deals live in $.store) ----------------

let uid = 0
const nextId = (p: string) => `${p}${Date.now().toString(36)}${(uid++).toString(36)}`
const running = new Map<string, { label: string; start: number }>()
const steps = { n: 0, failed: 0 }
let slowest = { ms: 0, label: '' }
let lastArt = Date.now()
let home = ''

async function place($: any, card: Card) {
  await update($, cards, list => [...list, card].slice(-300))
  await $.ui.place({ id: card.id })
}

// ---- fun cards ----------------------------------------------------------------------------

const funDir = () => `${home}/.config/fun`
const isOff = ($: any): Promise<boolean> => $.fs.exists(`${funDir()}/off`).catch(() => false)

async function readJson($: any, path: string): Promise<any> {
  try {
    return JSON.parse(await $.fs.read(path))
  } catch {
    return undefined
  }
}

// fun.max_tier in config.yaml, as `foremain fun` reads it (default `unusual`). A tier name that is
// not in TIERS leaves out every mind card, where the CLI refuses to run.
async function maxTier($: any): Promise<number> {
  const dir = ((await $.env.get('XDG_CONFIG_HOME')) as string | undefined) || `${home}/.config`
  const text: string = await $.fs.read(`${dir}/foremain/config.yaml`).catch(() => '')
  const m = /^fun:[ \t]*\n(?:[ \t]+.*\n)*?[ \t]+max_tier:[ \t]*['"]?([\w-]+)/m.exec(`${text}\n`)
  return TIERS.indexOf(m?.[1] ?? 'unusual')
}

// What names a card in withheld.json, as `foremain fun check` writes it.
const cardName = (kind: string, c: any): string =>
  kind === 'mind' ? `${c?.who ?? ''}: ${c?.quote ?? ''}` : String((kind === 'custom' ? c?.name : c?.title) ?? '')

async function packs($: any): Promise<Record<string, any[]>> {
  const max = await maxTier($)
  const within = (m: any) => { const t = TIERS.indexOf(m?.tier ?? 'classic'); return t >= 0 && t <= max }
  const dirs = [...(((await $.env.get('FUN_PACKS')) as string | undefined) ?? '').split(':').filter(Boolean), `${funDir()}/packs`, `${$.plugin.root}/packs`]
  const out: Record<string, any[]> = { mind: [], custom: [], card: [] }
  // Cards whose art `foremain fun check` found broken are withheld until fixed.
  const w = await readJson($, `${home}/.local/state/fun/withheld.json`)
  const broken = new Set<string>((w?.art ?? []).map((a: any) => `${a.deck}\n${a.card}\n${a.art}`))
  const shown = (kind: string) => (c: any) => !broken.has(`${kind}\n${cardName(kind, c)}\n${Array.isArray(c?.art) ? c.art.join('\n') : String(c?.art ?? '')}`)
  for (const dir of dirs) {
    const entries: any[] = await $.fs.list(dir).catch(() => [])
    for (const f of entries.map(e => String(e.name)).filter(n => n.endsWith('.json')).sort()) {
      const p = await readJson($, `${dir}/${f}`)
      if (!p || !Array.isArray(p.items) || !(DECKS as readonly string[]).includes(p.kind)) continue
      out[p.kind]!.push(...(p.kind === 'mind' ? p.items.filter(within) : p.items).filter(shown(p.kind)))
    }
  }
  return out
}

// `foremain fun check` lists the flashcards whose doc changed or went; every other flashcard that
// names its doc is shown. The wasm draw reads that as `docs`: repositories cloned, blobs at trunk.
async function docs($: any, flash: any[]): Promise<{ cloned: string[]; trunk: Record<string, string> }> {
  const w = await readJson($, `${home}/.local/state/fun/withheld.json`)
  const held = new Set<string>((w?.cards ?? []).map((c: any) => `${c.repo}:${c.source}:${c.blob}`))
  const cloned = new Set<string>()
  const trunk: Record<string, string> = {}
  for (const c of flash) {
    if (!c?.repo || !c?.source || !c?.blob) continue
    cloned.add(String(c.repo))
    if (!held.has(`${c.repo}:${c.source}:${c.blob}`)) trunk[`${c.repo}:${c.source}`] = String(c.blob)
  }
  return { cloned: [...cloned], trunk }
}

async function funCard($: any, only?: string): Promise<boolean> {
  const p = await packs($)
  const weights = { ...DEFAULT_WEIGHTS, ...(((await $.store.get('weights')) as Record<string, number> | undefined) ?? {}) }
  const deals = ((await $.store.get('deals')) as Record<string, unknown> | undefined) ?? {}
  const random = Array.from({ length: 64 }, Math.random)
  const r = call(OP.breakCard, { packs: p, weights, deals, only: only ?? null, docs: await docs($, p.card ?? []), random })
  await $.store.set('deals', r.deals ?? deals)
  if (!r.card) return false
  await place($, { id: nextId('a'), at: Date.now(), ...r.card } as Art)
  lastArt = Date.now()
  return true
}

async function funCommand($: any, args: string[]): Promise<{ text?: string }> {
  const [verb = 'on'] = args
  if (verb === 'off') {
    await $.fs.write(`${funDir()}/off`, '')
    return { text: 'Fun cards are off here and in `foremain fun`. /fun turns them back on.' }
  }
  if (verb === 'weights') {
    const w = { ...DEFAULT_WEIGHTS, ...(((await $.store.get('weights')) as Record<string, number> | undefined) ?? {}) }
    for (const kv of args.slice(1)) {
      const [k = '', v = ''] = kv.split('=')
      if (!(DECKS as readonly string[]).includes(k) || !/^\d+$/.test(v)) return { text: `${kv}: give DECK=N, DECK one of ${DECKS.join(', ')}` }
      w[k] = Number(v)
    }
    if (args.length > 1) await $.store.set('weights', w)
    return { text: DECKS.map(d => `${d}=${w[d]}`).join(' ') }
  }
  await $.fs.remove(`${funDir()}/off`).catch(() => undefined)
  const only = (DECKS as readonly string[]).includes(verb) ? verb : undefined
  return (await funCard($, only)) ? {} : { text: `No cards found. Packs go in ${funDir()}/packs.` }
}

// ---- drawing ------------------------------------------------------------------------------

const width = (s: string) => [...s].reduce((a, ch) => a + (/[ᄀ-ᅟ⺀-꓏가-힣豈-﫿︰-﹏＀-｠￠-￦]/.test(ch) ? 2 : 1), 0)

function artRows(c: Art): [string, string | undefined][] {
  const art = c.art ? c.art.split('\n').map(l => [l, 'cyan'] as [string, string]) : []
  const rows: [string, string | undefined][] = []
  if (c.deck === 'mind' || c.deck === 'fresh') rows.push(...art, ['', undefined])
  else if (c.deck === 'custom') {
    rows.push([c.title ?? '', 'yellow'], [c.sub ?? '', 'gray'], ['', undefined], ...art)
    if (c.stats?.length) rows.push(['', undefined])
    for (const [k, v] of c.stats ?? []) rows.push([`${k.padEnd(9)} ${'▰'.repeat(Math.trunc(v))}${'▱'.repeat(10 - Math.trunc(v))} ${v}`, 'magenta'])
    rows.push(['', undefined])
  } else rows.push([c.title ?? '', 'blue'], ['', undefined], ...art, ['', undefined])
  rows.push(...(c.text ?? []).map(l => [l, undefined] as [string, undefined]))
  rows.push(...(c.foot ?? []).map(l => [l, 'gray'] as [string, string]))
  return rows
}

function drawArt(c: Art, Box: any, Text: any) {
  const rows = artRows(c)
  const inner = Math.max(20, ...rows.map(([t]) => width(t)))
  const edge = `·${'┈'.repeat(inner + 2)}·`
  return (
    <Box flexDirection="column">
      <Text dimColor>{edge}</Text>
      {rows.map(([t, color]) => (
        <Text>
          <Text dimColor>┊ </Text>
          <Text color={color}>{t}</Text>
          {' '.repeat(inner - width(t))}
          <Text dimColor> ┊</Text>
        </Text>
      ))}
      <Text dimColor>{edge}</Text>
      <Text dimColor italic>{`  ${c.caption}`}</Text>
    </Box>
  )
}

function drawStep(c: Step, cols: number, Box: any, Text: any) {
  const clock = new Date(c.at).toTimeString().slice(0, 8)
  return (
    <Box flexDirection="column">
      <Text wrap="truncate-end">
        <Text color={c.ok ? 'green' : 'red'}>{c.ok ? '✓' : '✗'} </Text>
        <Text dimColor>{clock} </Text>
        {cut(c.label, Math.max(20, cols - 24))}
        <Text dimColor> {dur(c.ms)}</Text>
      </Text>
      {c.detail ? <Text color="red" wrap="truncate-end">{`  ${c.detail}`}</Text> : null}
    </Box>
  )
}

// ---- hooks --------------------------------------------------------------------------------

export const register: Register = on => {
  on('session.start', async ($, e, next) => {
    await load($)
    home = ((await $.env.get('HOME')) as string | undefined) ?? ''
    await $.command.register({ name: 'lens', description: 'foremain-lens: /lens watch | off' })
    await $.command.register({ name: 'fun', description: 'Turn fun cards on and show one now (/fun mind|custom|card, /fun weights mind=4 custom=1 card=1)' })
    await $.command.register({ name: 'nofun', description: 'Turn fun cards off, here and in `foremain fun`' })
    const saved = (await $.store.get('mode')) as Mode | undefined
    if (saved === 'watch' || saved === 'off') await update($, modeAtom, () => saved)
    $.clock.every(1000, () => {
      void (async () => {
        if ((await read($, modeAtom)) !== 'watch') return
        const now = Date.now()
        const long = [...running.values()].filter(r => now - r.start > 3000)
        $.ui.status(long.length ? long.map(r => `⏳ ${clip(r.label, 40)} ${dur(now - r.start)}`).join('  ') : undefined)
      })()
    })
    return next(e)
  })

  on('command.run', { command: 'lens' }, async ($, e) => {
    const verb = String(e.args || '').trim().split(/\s+/)[0] ?? ''
    if (verb !== 'watch' && verb !== 'off') return { text: `lens is in ${await read($, modeAtom)} mode. /lens watch | off` }
    await update($, modeAtom, () => verb)
    await $.store.set('mode', verb)
    if (verb === 'off') $.ui.status(undefined)
    return { text: `lens: ${verb}` }
  })
  on('command.run', { command: 'fun' }, async ($, e) => funCommand($, String(e.args || '').trim().split(/\s+/).filter(Boolean)))
  on('command.run', { command: 'nofun' }, async $ => funCommand($, ['off']))

  on('tool.call', async ($, e, next) => {
    if ((e as any).agentId) return next(e) // a subagent's steps are its own; its result is one step here
    const tool = String((e as any).tool)
    const id = String((e as any).tool_use_id ?? nextId('t'))
    const what = label(tool, e)
    const start = Date.now()
    running.set(id, { label: what, start })
    let ran: any
    try {
      ran = await next(e)
      return ran
    } finally {
      running.delete(id)
      const ms = Date.now() - start
      const ok = !(ran && (ran.isError || ran.deny))
      steps.n += 1
      if (!ok) steps.failed += 1
      if (ms >= slowest.ms) slowest = { ms, label: what }
      if ((await read($, modeAtom)) === 'watch') {
        const out = String(ran?.text ?? ran?.deny ?? '')
        const firstErr = ok ? '' : clip((out.split('\n').find(l => /error|fail|denied|refus|not found|exit/i.test(l)) ?? out).trim(), 160)
        await place($, { id: nextId('s'), kind: 'step', at: Date.now(), ok, label: what, ms, detail: firstErr })
        if (Date.now() - lastArt >= ART_EVERY_MS && !(await isOff($))) await funCard($).catch(() => false)
      }
    }
  }).catch(($, e, next) => next(e))

  on('ui.render', { component: 'AbovePrompt' }, async ($, e, next) => {
    const mode = await read($, modeAtom)
    if (mode === 'off' || !steps.n) return next(e)
    const { Text } = $.ui.resolve(e) as any
    return (
      <Text wrap="truncate-end">
        <Text color="blue" bold>◉ lens </Text>
        <Text dimColor>{mode} ┊ {steps.n} steps</Text>
        {steps.failed ? <Text color="red">, {steps.failed} failed</Text> : null}
        <Text dimColor> ┊ slowest: {clip(slowest.label || 'step', 28)} {dur(slowest.ms)}</Text>
      </Text>
    )
  })

  on('ui.render', { component: 'Placed' }, async ($, e, next) => {
    if ((e.props as any).plugin !== $.plugin.name) return next(e)
    const id = String((e.props as any).id)
    const card = (await read($, cards)).find(c => c.id === id)
    const { Box, Text } = $.ui.resolve(e) as any
    if (!card) return <Text dimColor>lens: card {id} is not in this session's saved state</Text>
    await load($)
    const cols = Math.max(40, Number((e as any).viewport?.columns) || 80)
    if (card.kind === 'step') return drawStep(card, cols, Box, Text)
    if (card.kind === 'art') return drawArt(card, Box, Text)
    return <Text dimColor>{card.text}</Text>
  })
}
