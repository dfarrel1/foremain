//! `cargo xtask vectors --lens <register.tsx> --fun <fun> --deck <name>`:
//! capture the phase 7 parity vectors (design 17) by running today's lens and
//! `fun`. `<name>` is today's name for the private deck, which the vectors
//! call `custom`; it is an argument so the tree never spells it.
//!
//! Today's lens is a TypeScript Claude Code mod and today's `fun` a Python
//! script, so the drivers that call them are a JavaScript and a Python
//! program. They are held here as text and written to a temporary directory
//! only while a person captures vectors: they run the tools being replaced,
//! and leave the tree with them. `register.tsx` is copied and bundled with
//! esbuild (run through `npx`) with an export line appended to the copy; the
//! original is never written. The drivers build their inputs from fixed
//! seeds, so a capture is repeatable. The lens cases, kept to the operations
//! `foremain.wasm` serves, go to `crates/foremain-wasm/tests/vectors/` and CI
//! compares `foremain.wasm` with them; the `fun` cases go to
//! `crates/foremain-core/tests/fixtures/fun.json` and CI compares
//! `foremain fun`'s core with them.

use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

/// esbuild, pinned: it only strips types and bundles the copy.
const ESBUILD: &str = "esbuild@0.25.5";

/// Appended to the copy of `register.tsx`: exports the functions the vectors
/// call and setters for the module state they need between cases. `@DECK@`
/// becomes the private deck name given to `capture`.
const EXPORTS: &str = r"
export { parseJson, parseDigest, digestText, tokenTally, editDiff, realLines, codeOf, byCode, deal, breakCard, drawFrom, mindCard, @DECK@Card as customFace, flashCard, freshCard, alreadySaid, narrate, updateMap, laneLine, workKind, labelFor, inputFor, dur, tok, cut, clip, pending, cards }
export const __set = {
  packs: () => { packs = null },
  lastMap: (v) => { lastMap = v },
  lastSaid: (v) => { lastSaid = v },
  srcRoot: () => { srcRoot = '' },
}
";

/// The mod runtime's `claude-code` module: atoms kept on the fake host.
const STUB: &str = r"export const atom = (key, init) => ({ key: key.key, init })
export const read = async ($, a) => ($.__atoms.has(a.key) ? $.__atoms.get(a.key) : a.init)
export const update = async ($, a, f) => { const v = f(await read($, a)); $.__atoms.set(a.key, v); return v }
";

const LENS_DRIVER: &str = r#"// Calls today's lens functions on generated inputs; prints the vectors.
import * as L from './lens.mjs'

let NOW = 1800000000000
Date.now = () => NOW
let RAND = []
let RI = 0
Math.random = () => { if (RI >= RAND.length) throw new Error('random stream ran out'); return RAND[RI++] }

// mulberry32: a small fixed-seed generator for inputs and random streams
function gen(seed) {
  let a = seed >>> 0
  return () => { a = (a + 0x6D2B79F5) >>> 0; let t = a; t = Math.imul(t ^ (t >>> 15), t | 1); t ^= t + Math.imul(t ^ (t >>> 7), t | 61); return ((t ^ (t >>> 14)) >>> 0) / 4294967296 }
}
const stream = (seed, n) => { const g = gen(seed); return Array.from({ length: n }, g) }

const SRC = '/u/src/github.com'
const strip = c => { if (!c) return c; const { id, at, ...rest } = c; return rest }
// Today's private deck is the generic `custom` deck (design 13.6, L6); the
// vectors are written with the generic name, never the private one.
const PRIVATE = process.env.FOREMAIN_VECTORS_DECK
const deckName = d => (d === 'custom' ? PRIVATE : d)
const ourName = d => (d === PRIVATE ? 'custom' : d)
const CAP = '✦ for fun · ' + PRIVATE + ' card'
const SUB = PRIVATE[0].toUpperCase() + PRIVATE.slice(1)
function rename(v) {
  if (Array.isArray(v)) return v.map(rename)
  if (!v || typeof v !== 'object') return v
  const o = {}
  for (const [k, x] of Object.entries(v)) o[k] = k === 'deck' && x === PRIVATE ? 'custom' : k === 'sub' && x === SUB ? 'Card' : k === 'caption' && typeof x === 'string' ? x.replace(CAP, '✦ for fun · custom card') : rename(x)
  return o
}

function fake(o = {}) {
  const files = { ...(o.files || {}) }
  const dirs = new Set(o.dirs || [])
  for (const r of o.cloned || []) dirs.add(`${SRC}/${r}/.git`)
  const store = new Map(Object.entries(JSON.parse(JSON.stringify(o.store || {}))))
  const calls = []
  const run = async argv => {
    const [cmd, ...a] = argv
    if (cmd === 'printenv') return { exitCode: 0, stdout: a[0] === 'HOME' ? '/u\n' : '\n', stderr: '' }
    if (cmd === 'hostname') return { exitCode: 0, stdout: 'host-a\n', stderr: '' }
    if (cmd === 'git' && a[2] === 'rev-parse') {
      const repo = a[1].slice(SRC.length + 1)
      const source = a[3].slice('origin/main:'.length)
      const b = (o.trunk || {})[`${repo}:${source}`]
      return b === undefined ? { exitCode: 128, stdout: '', stderr: 'fatal' } : { exitCode: 0, stdout: b + '\n', stderr: '' }
    }
    if (cmd === 'sh' && /^ls "/.test(a[1] || '')) {
      const dir = a[1].match(/^ls "([^"]+)"/)[1]
      const names = Object.keys(files).filter(p => p.startsWith(dir + '/') && p.endsWith('.jsonl')).sort()
      return { exitCode: 0, stdout: names.join('\n'), stderr: '' }
    }
    return { exitCode: 0, stdout: '', stderr: '' }
  }
  const $ = {
    __atoms: new Map(), __files: files, __store: store, __calls: calls,
    plugin: { root: '/plugin', name: 'lens' },
    store: { get: async k => store.get(k), set: async (k, v) => { store.set(k, JSON.parse(JSON.stringify(v))) }, delete: async k => { store.delete(k) } },
    fs: {
      read: async (p, opt) => {
        if (!(p in files)) throw new Error('ENOENT ' + p)
        if (opt && opt.as === 'bytes') return { base64: Buffer.from(files[p], 'utf8').subarray(opt.offset, opt.offset + opt.length).toString('base64') }
        return files[p]
      },
      write: async (p, t) => { files[p] = t },
      list: async d => {
        const pre = d + '/'
        const names = Object.keys(files).filter(p => p.startsWith(pre) && !p.slice(pre.length).includes('/'))
        if (!names.length) throw new Error('ENOENT ' + d)
        return names.map(p => ({ name: p.slice(pre.length) }))
      },
      exists: async p => p in files || dirs.has(p),
      stat: async p => { if (!(p in files)) throw new Error('ENOENT'); return { size: Buffer.byteLength(files[p]) } },
    },
    process: { run: async argv => run(argv) },
    model: {
      complete: async q => {
        calls.push(q.system.slice(0, 24))
        const text = q.system.startsWith('You narrate') ? o.reply : q.system.startsWith('You keep a work map') ? o.mapReply : q.system.startsWith('You make one small') ? o.freshReply : undefined
        return text === undefined ? { isAnswered: false, reason: 'stub' } : { isAnswered: true, text, usage: {} }
      },
    },
    ui: { place: async () => ({ isPlaced: true }), notify: async () => {}, status: () => {} },
    session: { info: async () => ({ configRoot: '/u/.claude', transcriptPath: '' }), id: async () => 'session-a', cwd: async () => '/work/repo-a' },
    prompt: { submit: async () => {} },
  }
  return $
}

const cases = []
// Only the operations foremain.wasm serves: break card, label, dur, cut, clip.
const KEEP = [11, 20, 22, 24, 25]
const add = (name, op, request, response) => KEEP.includes(op) && cases.push({ name, op, request, response: response === undefined ? null : rename(response) })

// 1 parseJson
const JSONS = ['no braces here', '{"a":1}', 'prefix {"headline":"x","n":[1,2.5,-3e-7,1e21]} suffix', '{"a":1} and {"b":2}', '{bad json}', '}{', '{"nested":{"k":"v"}} trailing } brace',
  '{"u":"\\u00e9 ✓ 😀","big":12345678901234567890,"neg":-0.5}', '```json\n{"x":true,"y":null,"z":[]}\n```', '{"2":"b","1":"a","k":{"z":1,"y":2}}', '', '{}']
JSONS.forEach((t, i) => add(`parseJson ${i}`, 1, { text: t }, { value: L.parseJson(t) }))

// 2 parseDigest and digestText
const DIGESTS = ['{"needs":[{"session":"repo-a · fix","what":"approve the release plan"}],"moving":[],"stuck":[{"session":"s2","what":"waiting on CI for a long long long long long long long time"}],"dupes":[]}',
  'text before {"needs":[1,"x",null,{"what":5}],"moving":[{"session":"a"},{"session":"b"},{"session":"c"},{"session":"d"},{"session":"e"}]} after',
  'not json', '{"dupes":"nope","stuck":[{"session":"a very long session name that is longer than forty units","what":"w"}]}', '{"needs":[]}']
DIGESTS.forEach((t, i) => { const d = L.parseDigest(t); add(`parseDigest ${i}`, 2, { text: t }, { digest: d, text: d ? L.digestText(d) : '' }) })

// 3 tokenTally
const g3 = gen(3)
const pick = (g, xs) => xs[Math.floor(g() * xs.length)]
const TOOLS = [['Edit', { file_path: '/w/a.rs' }], ['Read', { file_path: '/w/b.rs' }], ['Bash', { command: 'cargo test -p x' }], ['Bash', { command: 'git push origin HEAD' }], ['Bash', { command: 'gh pr checks 12 --watch' }],
  ['Bash', { command: 'sleep 30' }], ['Bash', { command: 'ssh host-b uptime' }], ['Bash', { command: 'make deploy' }], ['Bash', { command: 'python3 x.py' }], ['Bash', {}], ['TodoWrite', {}], ['Agent', { prompt: 'p' }], ['ToolSearch', { query: 'q' }], ['Grep', { pattern: 'x' }]]
function transcript(g, n, side) {
  const lines = []
  for (let i = 0; i < n; i++) {
    const id = `msg_${Math.floor(g() * n * 0.7)}`
    const u = { input_tokens: Math.floor(g() * 5000), cache_creation_input_tokens: Math.floor(g() * 20000), cache_read_input_tokens: Math.floor(g() * 200000), output_tokens: Math.floor(g() * 3000) }
    const k = Math.floor(g() * 3)
    const content = Array.from({ length: k }, (_, j) => { const [name, input] = pick(g, TOOLS); return { type: 'tool_use', id: `tu_${i}_${j}`, name, input } })
    if (g() < 0.3) content.unshift({ type: 'text', text: 'working' })
    const rec = { type: 'assistant', uuid: `u${i}`, message: { id: g() < 0.1 ? undefined : id, role: 'assistant', usage: u, content } }
    if (side || g() < 0.1) rec.isSidechain = true
    lines.push(JSON.stringify(rec))
    if (g() < 0.2) lines.push(JSON.stringify({ type: 'user', message: { content: 'next', usage: 'not here' } }))
    if (g() < 0.05) lines.push('{"type":"assistant","usage" broken line')
  }
  return lines.join('\n') + '\n'
}
for (let c = 0; c < 6; c++) {
  const main = transcript(g3, 5 + c * 5, false) + (c % 2 ? '{"type":"assistant","message":{"id":"partial","usage":{"input_tokens":9}}}' : '')
  const subs = Array.from({ length: c % 3 }, (_, i) => transcript(g3, 4 + i * 3, i % 2 === 1))
  const files = { [`/t/s${c}.jsonl`]: main }
  subs.forEach((s, i) => { files[`/t/s${c}/subagents/agent-${i}.jsonl`] = s })
  const $ = fake({ files })
  add(`tokenTally ${c}`, 3, { main, subagents: subs }, await L.tokenTally($, `/t/s${c}.jsonl`))
}
add('tokenTally empty', 3, { main: '', subagents: [] }, await L.tokenTally(fake({ files: { '/t/e.jsonl': '' } }), '/t/e.jsonl'))

// 4 editDiff
const FILE = Array.from({ length: 30 }, (_, i) => `line ${i + 1}`).join('\n')
const EDITS = [
  [FILE.replace('line 12', 'LINE 12'), 'line 10\nline 11\nline 12\nline 13\nline 14', 'line 10\nline 11\nLINE 12\nline 13\nline 14'],
  [FILE, 'a\nb', 'a\nb\nc'],
  [null, 'x', 'y'],
  [FILE.replace('line 5', 'one\ntwo\nthree'), 'line 4\nline 5\nline 6', 'line 4\none\ntwo\nthree\nline 6'],
  [FILE, 'same', 'same'],
  [FILE, '', 'new text'],
  [FILE.replace('line 20\n', ''), 'line 19\nline 20\nline 21', 'line 19\nline 21'],
  [FILE, Array.from({ length: 70 }, (_, i) => `o${i}`).join('\n'), Array.from({ length: 70 }, (_, i) => `n${i}`).join('\n')],
  [FILE, 5, 'x'],
]
for (const [i, [text, o, n]] of EDITS.entries()) {
  const $ = fake({ files: text === null ? {} : { '/w/f.rs': text } })
  add(`editDiff ${i}`, 4, { file_text: text, old_string: o, new_string: n }, await L.editDiff($, '/w/f.rs', o, n))
}

// 5 realLines
const SNIPS = [
  [{ language: 'text', code: 'x', ref: '/w/f.rs:10-12' }, true], [{ language: 'bash', code: 'a\nb\nc', ref: '/w/f.rs:3' }, true], [{ language: 'text', code: 'x', ref: '/w/f.rs:28 – 40' }, true],
  [{ language: 'text', code: 'x', ref: '/w/f.rs:99' }, true], [{ language: 'go', code: 'x', ref: '/w/missing.rs:4-5' }, false], [{ language: 'text', code: 'x', ref: 'command output' }, true],
  [{ language: 'text', code: 'x', ref: '/w/notes.unknownext:2' }, true], [{ language: 'text', code: 'x', ref: '/w/f.rs:12-10' }, true], [{ language: 'text', code: 'x\ny', ref: '/w/f.rs:1' }, true],
]
for (const [i, [sn, has]] of SNIPS.entries()) {
  const path = sn.ref.split(':')[0]
  const files = has ? { [path]: FILE } : {}
  add(`realLines ${i}`, 5, { snippet: sn, files }, await L.realLines(fake({ files }), sn))
}

// 6 codeOf
const g6 = gen(6)
const IDS = ['', 'a', 'b1', 'é', '😀x', 'ex1', 'zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz']
for (let i = 0; i < 40; i++) IDS.push(`${pick(g6, ['b', 'x', 'm', 'd', 's', 'a'])}${Math.floor(1.7e12 + g6() * 1e11).toString(36)}${Math.floor(g6() * 1000).toString(36)}`)
IDS.forEach((id, i) => add(`codeOf ${i}`, 6, { id }, { code: L.codeOf(id) }))

// 7 byCode
{
  const list = IDS.slice(7, 27).map((id, i) => ({ id, kind: ['beat', 'decision', 'map', 'note', 'step'][i % 5], at: i }))
  const $ = fake()
  $.__atoms.set('cards', list)
  const KINDS = [['beat', 'decision', 'map'], ['decision'], ['beat']]
  const codes = [L.codeOf(list[0].id), L.codeOf(list[6].id), '1', '3', '9', '10', '0', 'zz', L.codeOf(list[5].id).toUpperCase()]
  for (const [ki, kinds] of KINDS.entries()) for (const code of codes) {
    const ids = list.filter(c => kinds.includes(c.kind)).map(c => c.id)
    const hit = await L.byCode($, code, kinds)
    add(`byCode ${ki} ${code}`, 7, { ids, code }, { index: hit ? ids.indexOf(hit.id) : null })
  }
}

// 8 deal
for (let c = 0; c < 12; c++) {
  const n = [1, 2, 3, 5, 8, 13, 50, 7, 7, 7, 4, 100][c]
  const state = c === 8 ? { n: 7, order: [3, 1] } : c === 9 ? { n: 6, order: [1, 2] } : c === 10 ? { n: 4, order: [] } : undefined
  const random = stream(800 + c, n + 2)
  const $ = fake({ store: state ? { 'deal:mind': state } : {} })
  RAND = random; RI = 0
  const index = await L.deal($, 'mind', n)
  add(`deal ${c}`, 8, { state: state ?? null, n, random }, { index, state: $.__store.get('deal:mind'), used: RI })
}

// pack items
const g9 = gen(9)
const word = () => pick(g9, ['entropy', 'channel', 'graph', 'proof', 'loop', 'cache', 'signal', 'model', 'order', 'noise', 'state', 'field', 'limit', 'tree'])
const sentence = n => Array.from({ length: n }, word).join(' ')
const TIERS = ['classic', 'deep-cut', 'unusual', undefined]
const minds = Array.from({ length: 9 }, (_, i) => ({ who: `Person ${String.fromCharCode(65 + i)}`, field: 'a field', quote: sentence(4 + i * 3), source: `Book ${i}, 19${50 + i}`,
  concept: i % 4 === 3 ? undefined : `concept ${i}`, tier: TIERS[i % 4], ...(i % 3 === 0 ? { english: sentence(5) } : {}), ...(i === 4 ? { verdict: 'title' } : {}),
  art: i % 2 ? [' ─▶[A]─▶ ', '\tindented', 'x'.repeat(70)] : ' a\n b\tc' }))
minds.push({ quote: 'no who' })
const customs = Array.from({ length: 6 }, (_, i) => ({ name: `Card ${i}`, ...(i % 3 ? { rarity: ['common', 'uncommon', 'rare', 'mythic', 'odd'][i % 5] } : {}), ...(i === 2 ? {} : { type: `Type ${i}` }),
  stats: i === 3 ? { '2': 4, speed: 12, grit: '7', luck: -2, wit: 'x', extra: 5 } : { zeal: i, calm: 10 - i, poise: 3.5 }, ...(i === 4 ? { caper: sentence(9) } : { ability: sentence(6 + i) }),
  ...(i % 2 ? { flavor: sentence(7) } : {}), art: ['  /\\', ' /  \\'] }))
const flashes = Array.from({ length: 8 }, (_, i) => ({ title: `Idea ${i}`, idea: i % 3 === 0 ? sentence(12) : [sentence(5), sentence(16)], art: ['[x]'],
  ...(i % 4 !== 3 ? { repo: `org-a/repo-${i % 2}`, source: i === 5 ? 'docs/' + 'very-long-path-segment/'.repeat(4) + 'design.md' : `docs/doc-${i}.md`, blob: `b${i}` } : {}),
  ...(i % 2 ? { status: ['built', 'designed', 'partly built', 'odd'][i % 4], checked: `2026-0${(i % 9) + 1}-01` } : {}) }))
flashes.push({ title: 'source only', idea: 'x', source: 'a/b.md' })
const DOCS = { cloned: ['org-a/repo-0'], trunk: { 'org-a/repo-0:docs/doc-0.md': 'b0', 'org-a/repo-0:docs/doc-2.md': 'changed', 'org-a/repo-0:docs/doc-4.md': 'b4' } }

// 12 card faces
minds.forEach((m, i) => add(`mindCard ${i}`, 12, { deck: 'mind', item: m }, strip(L.mindCard(m))))
customs.forEach((m, i) => add(`customCard ${i}`, 12, { deck: 'custom', item: m }, strip(L.customFace(m))))
flashes.forEach((m, i) => add(`flashCard ${i}`, 12, { deck: 'card', item: m }, strip(L.flashCard(m))))

const PACKS = { mind: minds.slice(0, 9), custom: customs, card: flashes }
function packFiles(packs) {
  const files = {}
  for (const [d, items] of Object.entries(packs)) if (items.length) files[`/plugin/packs/${d}.json`] = JSON.stringify({ kind: deckName(d), items })
  files['/u/.config/fun/packs/broken.json'] = '{not json'
  return files
}

// 10 drawFrom
for (let c = 0; c < 10; c++) {
  const deck = ['mind', 'custom', 'card'][c % 3]
  const packs = c === 9 ? { ...PACKS, card: flashes.slice(2, 3) } : PACKS
  const state = c === 4 ? { n: 6, order: [5, 0] } : null
  const random = stream(1000 + c, 40)
  const st = state ? { [`deal:${deckName(deck)}`]: state } : {}
  const $ = fake({ files: packFiles(packs), store: st, ...DOCS })
  L.__set.packs(); L.__set.srcRoot()
  RAND = random; RI = 0
  const card = await L.drawFrom($, deckName(deck))
  add(`drawFrom ${c}`, 10, { deck, items: packs[deck], state, docs: DOCS, random }, { card: strip(card), state: $.__store.get(`deal:${deckName(deck)}`) ?? null, used: RI })
}

// 11 breakCard
const WEIGHTS = [{}, { mind: 0, fresh: 0 }, { mind: 0, fresh: 0, custom: 0 }, { fresh: 5 }, { card: 3, mind: 1 }, { mind: 0, fresh: 0, custom: 0, card: 0 }]
for (let c = 0; c < 18; c++) {
  const weights = WEIGHTS[c % WEIGHTS.length]
  const only = c === 13 ? 'card' : c === 14 ? 'custom' : null
  const packs = c === 15 ? { mind: [], custom: customs, card: [] } : PACKS
  const deals = c % 4 === 1 ? { mind: { n: 9, order: [2, 7] }, card: { n: 9, order: [1] } } : {}
  const store = { artWeights: Object.fromEntries(Object.entries(weights).map(([k, v]) => [deckName(k), v])) }
  for (const [d, s] of Object.entries(deals)) store[`deal:${deckName(d)}`] = s
  const random = stream(1100 + c, 40)
  const $ = fake({ files: packFiles(packs), store, ...DOCS, freshReply: c % 2 ? undefined : '{"concept":"a","line":"x","art":["-"]}' })
  L.__set.packs(); L.__set.srcRoot()
  RAND = random; RI = 0
  const before = JSON.stringify([...$.__store.entries()].filter(([k]) => k.startsWith('deal:')))
  const card = await L.breakCard($, only ? deckName(only) : undefined)
  const outDeals = Object.fromEntries([...$.__store.entries()].filter(([k]) => k.startsWith('deal:')).map(([k, v]) => [ourName(k.slice(5)), v]))
  const fresh = $.__calls.some(s => s.startsWith('You make one small'))
  let deck = fresh ? 'fresh' : card ? card.deck : null
  if (!deck && before !== JSON.stringify([...$.__store.entries()].filter(([k]) => k.startsWith('deal:')))) throw new Error(`breakCard ${c}: drew from a deck and showed nothing; pick other inputs`)
  add(`breakCard ${c}`, 11, { packs, weights, deals, only, docs: DOCS, random }, { deck, card: fresh ? null : strip(card), deals: outDeals, used: RI })
}

// 13 freshCard
const FRESH = ['{"concept":"Zeno","who":"a philosopher","line":"Halves forever, yet you arrive.","art":["|----|--|-|","1   1/2 1/4", "3", "4", "5", "6", "7", "8"]}', 'x {"line":"no art"} y', '{"concept":"c","line":"","art":[]}', 'nothing', '{"line":"l","art":"not an array"}', '{"line":"long ' + sentence(30) + '","art":[]}', '{"concept":null,"line":"l","art":["a\tb"]}']
for (const [i, t] of FRESH.entries()) {
  const recent = i === 5 ? Array.from({ length: 50 }, (_, k) => `c${k}`) : ['old']
  const $ = fake({ freshReply: t, store: { freshRecent: recent } })
  const card = await L.freshCard($)
  add(`freshCard ${i}`, 13, { reply: t, recent }, card ? { card: strip(card), recent: $.__store.get('freshRecent') } : null)
}

// 15 alreadySaid
const SAID = [['Fixed the build cache in deploy.sh', 'I fixed the build cache in deploy.sh just now.'], ['Fixed the build cache in deploy.sh', 'Nothing related.'], ['Tests pass: 142 of 142 in 3.2s', 'All 142 tests pass in 3.2s, ran them.'],
  ['Tests pass: 142 of 142 in 3.2s', 'Ran 142.'], ['short one', 'short one'], ['Merged PR #12 after checks went green', ''], ['Running migrations on staging database', 'migration running staging databases now'], ['Ünïcode Wörds Here Matter', 'ünïcode wörds here matter']]
SAID.forEach(([h, r], i) => add(`alreadySaid ${i}`, 15, { headline: h, reply: r }, { said: L.alreadySaid(h, r) }))

// 16 narrate
const NARR = [
  { reply: '{"headline":"deploy.sh refuses a plain checkout without the .built marker","insight":"guard","evidence":{"level":"verified","basis":"read at /w/f.rs:3"},"snippet":{"language":"bash","code":"x\\ny","ref":"/w/f.rs:3-4"},"concept":"markers"}', said: [] },
  { reply: 'Here: {"headline":"The build cache was fixed in the deploy script","insight":"","evidence":{"level":"bogus"},"snippet":{"code":"   "},"concept":""}', said: ['I fixed the build cache in the deploy script.'] },
  { reply: '{"headline":"Choosing a cache","decision":{"class":"design","title":"Redis or database for tokens?","why":"latency","options":[{"name":"Database","consequence":"one store","tags":["durable","bogus"],"recommended":true},{"name":"Redis","tags":["risk-deps"],"tag_why":{"risk-deps":"two stores disagree","other":"x"},"tag_fix":{"risk-deps":"short TTL"},"tradeoffs":["a","b","c"]},{"name":"Push the branch","tags":["risk-live"],"tag_why":{"risk-live":"CI reruns"}}],"asks_operator":true,"if_silent":"database"}}', said: ['Which one do you want?'] },
  { reply: '{"headline":"Deploy","decision":{"class":"accountability","title":"Deploy now?","options":[{"name":"Deploy to prod","tags":["risk-live"],"tag_why":{"risk-live":"restarts prod host"}},{"name":"Wait"}],"asks_operator":true}}', said: ['Proceeding.'] },
  { reply: '{"headline":"Pin it","decision":{"class":"default","title":"Pin?","options":[{"name":"Pin"},{"name":"Float"}],"asks_operator":true}}', said: ['Should I pin it?'] },
  { reply: '{"headline":"One option only","decision":{"title":"t","options":[{"name":"x"}]}}', said: [] },
  { reply: '{"headline":5}', said: [] },
  { reply: 'no json at all', said: [] },
  { reply: '{"headline":"Snippet from a missing file","snippet":{"language":"","code":"a","ref":"/w/gone.py:7-9"},"evidence":{"level":"guess","basis":null}}', said: [], lastSaid: 'earlier reply' },
  { reply: '{"headline":"Odd class","decision":{"class":"weird","title":"Pick?","options":[null,"str",{"name":12,"tags":"x","recommended":0}],"asks_operator":false}}', said: ['?'] },
]
for (const [i, c] of NARR.entries()) {
  NOW += 60000
  const files = { '/w/f.rs': FILE }
  const $ = fake({ reply: c.reply, files, dirs: ['/u/.config/fun/off'] })
  L.__set.lastSaid(c.lastSaid ?? '')
  L.pending.length = 0
  for (const t of c.said) L.pending.push({ kind: 'say', text: t })
  L.pending.push({ kind: 'tool', tool: 'Bash', label: 'x', input: 'x', ok: true, ms: 5, out: '' })
  await L.narrate($)
  const list = (await $.__atoms.get('cards')) || []
  const beat = list.find(x => x.kind === 'beat')
  const dec = list.find(x => x.kind === 'decision')
  let response = null
  if (beat) {
    const { suppressed, ...b } = strip(beat)
    let decision = null
    let ask = false
    if (dec) { const { askId, ...d } = strip(dec); decision = d; ask = !!askId }
    response = { beat: b, suppressed: !!suppressed, decision, ask }
  }
  add(`narrate ${i}`, 16, { reply: c.reply, said: c.said, last_said: c.lastSaid ?? '', files }, response)
}

// 17 updateMap
{
  const replies = [
    '{"mainline":[{"name":"reproduce the bug","state":"done"},{"name":"write the failing test","state":"active"},{"name":"fix","state":"weird"}],"offshoots":[],"sidequests":[{"name":"readme"}],"eta":"~30 min","eta_basis":"two steps left"}',
    '{"mainline":[{"name":"reproduce the bug","state":"done"},{"name":"write the failing test","state":"done"},{"name":"fix","state":"todo"},{"name":"a","state":"todo"},{"name":"b"},{"name":"c"},{"name":"d"},{"name":"e"},{"name":"f"}],"offshoots":[{"name":"1"},{"name":"2"},{"name":"3"},{"name":"4"},{"name":"5"},{"name":"6"}],"sidequests":"x"}',
    'no map', '{"mainline":"not a list"}', '{"mainline":[],"eta":null,"eta_basis":7}', '{"mainline":[{"name":"' + 'n'.repeat(60) + '","state":"blocked"}]}',
  ]
  let prev = null
  for (const [i, r] of replies.entries()) {
    NOW += 3600000
    const $ = fake({ mapReply: r })
    L.__set.lastMap(prev)
    const m = await L.updateMap($, true)
    add(`updateMap ${i}`, 17, { prev, reply: r, now: NOW }, m)
    if (m) prev = m
  }
}

// 18 laneLine
{
  const items = [[{ name: 'a', state: 'done', touched: NOW }, { name: 'b', state: 'active', touched: NOW - 1000 }, { name: 'c', state: 'todo' }],
    [{ name: 'a', state: 'done' }], [{ name: 'old', state: 'active', touched: NOW - 90000000 }, { name: 'x', state: 'blocked', touched: NOW }, { name: 'y', state: 'todo', touched: NOW }],
    [], [{ name: 'q', state: 'odd' }], [{ name: 'p', state: 'todo', touched: String(NOW - 5) }]]
  items.forEach((it, i) => add(`laneLine ${i}`, 18, { label: 'main', items: it, now: NOW }, { line: L.laneLine('main', it) }))
}

// 19 workKind
const CMDS = ['cargo test', 'cd /w && timeout 900 cargo test', 'FOO=1 BAR=2 npm run build', 'export X=1; gh pr checks 5 --watch', 'gh pr create --fill', 'git status', 'sed -n 1,5p f', 'sed -i s/a/b/ f', 'find . -name x', 'find . -delete',
  'nohup sleep 5', 'sudo env X=1 nice make', 'abus post info hi', 'foremain bus read', 'foremain track list', 'curl -s url', 'python3 x.py', '', '   ', 'A=1', 'cd x', 'timeout 5', 'while true; do x; done', 'ls -la | wc -l', 'rg foo && cargo build']
CMDS.forEach((c, i) => add(`workKind Bash ${i}`, 19, { tool: 'Bash', input: c }, { kind: L.workKind('Bash', c) }))
for (const t of ['Edit', 'Write', 'MultiEdit', 'NotebookEdit', 'Read', 'Grep', 'Glob', 'LS', 'WebFetch', 'WebSearch', 'Monitor', 'TaskOutput', 'BashOutput', 'TaskStop', 'KillShell', 'SendMessage', 'Agent', 'Task', 'TodoWrite', 'ToolSearch', 'mcp__x__y']) add(`workKind ${t}`, 19, { tool: t, input: '{}' }, { kind: L.workKind(t, '{}') })

// 20 labelFor and 21 inputFor
const EVENTS = [['Bash', { tool: 'Bash', tool_use_id: 't1', command: 'cargo   test\n  -p x', description: '' }], ['Bash', { tool: 'Bash', command: 'x', description: 'Run the tests' }], ['Bash', { command: 'y'.repeat(100) }],
  ['Read', { file_path: '/u/src/github.com/org-a/repo/src/lib.rs' }], ['Edit', { file_path: '/w/repo/crates/a.rs', old_string: 'a'.repeat(700), new_string: 'b' }], ['Edit', { file_path: '/w/a.rs' }], ['Write', { file_path: 'relative.txt' }],
  ['Grep', { pattern: 'fn main', path: '/w' }], ['Glob', { pattern: '*.rs' }], ['Agent', { prompt: 'Investigate   the\nflaky test in detail please, all of it, thoroughly, now' }], ['Agent', { description: 'Explore', prompt: 'x' }],
  ['WebFetch', { tool: 'WebFetch', tool_use_id: 'u', url: 'https://example.com/' + 'p'.repeat(300), prompt: 'summarise' }], ['ToolSearch', { query: 'select:Read', max_results: 3, '2': 'two', '1': 'one' }], ['Bash', { tool: 'Bash', command: 5 }]]
EVENTS.forEach(([t, e], i) => { add(`labelFor ${i}`, 20, { tool: t, event: e }, { label: L.labelFor(t, e) }); add(`inputFor ${i}`, 21, { tool: t, event: e }, { input: L.inputFor(t, e) }) })

// 22 dur, 23 tok, 24 cut, 25 clip
for (const ms of [0, 5, 999, 1000, 1499, 1500, 59499, 59500, 60000, 61000, 125000, 3599999, 3600000, 7322500, 12.5]) add(`dur ${ms}`, 22, { ms }, { text: L.dur(ms) })
for (const n of [0, 7, 999, 999.5, 1000, 1049, 1050, 1250, 9949, 9950, 9999, 10000, 34567, 999999, 1000000, 1250000, 10500000, 2e9, 1.25e9, 3.5e10, -1500, -0.5, 12.4]) add(`tok ${n}`, 23, { n }, { text: L.tok(n) })
const CUTS = [['short', 10], ['exactly ten', 11], ['a longer line of text', 10], ['emoji 😀😀 here', 8], ['😀', 1], ['', 0], ['abc', 1], ['✓ check mark ✗', 6], ['日本語のテキスト', 5]]
CUTS.forEach(([s, w], i) => add(`cut ${i}`, 24, { text: s, width: w }, { text: L.cut(s, w) }))
const CLIPS = [['short', 10], ['a longer line', 5], ['', 0], ['exact', 5], ['é😀x', 3], ['multi\nline', 3]]
CLIPS.forEach(([s, n], i) => add(`clip ${i}`, 25, { text: s, n }, { text: L.clip(s, n) }))

process.stdout.write(JSON.stringify(cases, null, 1))
"#;

const FUN_DRIVER: &str = r#"# Calls today's fun on generated inputs; prints the vectors.
import contextlib, importlib.machinery, importlib.util, io, json, random, sys, tempfile, types
from pathlib import Path

loader = importlib.machinery.SourceFileLoader("fun_today", sys.argv[1])
spec = importlib.util.spec_from_loader("fun_today", loader)
fun = importlib.util.module_from_spec(spec)
loader.exec_module(fun)
card_state_today = fun.card_state

tmp = Path(tempfile.mkdtemp())
fun.CONF = tmp / "conf"
fun.STATE = tmp / "state"
# Today's private deck is the generic `custom` deck (design 13.6, L6).
PRIVATE = sys.argv[2]
ours = lambda d: "custom" if d == PRIVATE else d
theirs = lambda d: PRIVATE if d == "custom" else d
cases = []

CONFIGS = [
    (1, {"mind": 9, "custom": 6, "card": 8}, {}, None, {}, [], 20),
    (42, {"mind": 9, "custom": 6, "card": 8}, {"mind": 0}, None, {}, ["card:1", "card:3", "card:5"], 20),
    (7, {"mind": 3, "custom": 0, "card": 4}, {}, None, {"mind": {"n": 3, "order": [2]}}, [], 12),
    (2**33 + 9, {"mind": 9, "custom": 6, "card": 8}, {"card": 5, "custom": 2}, None, {}, ["card:0", "card:2", "card:4", "card:6"], 25),
    (0, {"mind": 5, "custom": 6, "card": 2}, {}, "card", {}, ["card:0"], 6),
    (123, {"mind": 5, "custom": 6, "card": 2}, {}, "custom", {"custom": {"n": 7, "order": [1, 2]}, "mind": {"n": 5, "order": [0]}}, [], 8),
    (5, {"mind": 0, "custom": 0, "card": 0}, {}, None, {}, [], 2),
    (99, {"mind": 4, "custom": 1, "card": 3}, {"mind": 0, "custom": 0}, None, {}, ["card:0", "card:1", "card:2"], 3),
]
for seed, sizes, weights, only, deals, withheld, draws in CONFIGS:
    for p in (fun.CONF / "weights.json", fun.STATE / "deal.json", fun.STATE / "last.json"):
        p.unlink(missing_ok=True)
    if weights:
        fun.write_json(fun.CONF / "weights.json", {theirs(k): v for k, v in weights.items()})
    if deals:
        fun.write_json(fun.STATE / "deal.json", {theirs(k): v for k, v in deals.items()})
    decks = {theirs(d): [{"deck": theirs(d), "i": i} for i in range(n)] for d, n in sizes.items()}
    fun.load = lambda decks=decks: decks
    fun.card_state = lambda it, w=withheld: "changed" if f"card:{it['i']}" in w else "ok"
    fun.rows_for = lambda deck, it, w: ([(json.dumps({"deck": deck, "index": it["i"]}), "")], "")
    fun.frame = lambda rows, cap: rows[0][0]
    random.seed(seed)
    out = []
    for _ in range(draws):
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf), contextlib.redirect_stderr(io.StringIO()):
            fun.main([theirs(only)] if only else [])
        line = buf.getvalue().strip()
        d = json.loads(line) if line else None
        out.append({"deck": ours(d["deck"]), "index": d["index"]} if d else None)
    after = fun.read_json(fun.STATE / "deal.json", {})
    cases.append({"name": f"fun draw seed {seed}", "op": 30,
                  "request": {"seed": seed, "sizes": sizes, "weights": weights, "only": only, "deals": deals, "withheld": withheld, "draws": draws},
                  "response": {"draws": out, "deals": {ours(k): v for k, v in after.items()}}})

# Flashcard withholding: card_state against fake clones and a fake git.
src = tmp / "src"
fun.SRC = src
CARDS = [
    ({"repo": "org-a/r", "source": "d.md", "blob": "b1"}, True, "b1"),
    ({"repo": "org-a/r", "source": "d.md", "blob": "b1"}, True, "b2"),
    ({"repo": "org-a/r", "source": "d.md", "blob": "b1"}, True, None),
    ({"repo": "org-a/r", "source": "d.md", "blob": "b1"}, False, "b1"),
    ({"repo": "org-a/r", "source": "d.md"}, True, "b1"),
    ({"repo": "", "source": "d.md", "blob": "b1"}, True, "b1"),
    ({"title": "no doc"}, True, None),
    ({"repo": "org-a/r", "source": "d.md", "blob": 7}, True, "7"),
]
import shutil
for i, (card, cloned, blob) in enumerate(CARDS):
    shutil.rmtree(src, ignore_errors=True)
    if cloned and card.get("repo"):
        (src / card["repo"] / ".git").mkdir(parents=True)
    def run(argv, capture_output, text, timeout, blob=blob):
        return types.SimpleNamespace(returncode=0 if blob is not None else 128, stdout=(blob or "") + "\n")
    fun.subprocess = types.SimpleNamespace(run=run)
    state = card_state_today(card)
    cases.append({"name": f"card_state {i}", "op": 14,
                  "request": {"card": card, "cloned": cloned, "trunk_blob": blob},
                  "response": {"state": state, "shown": state in ("ok", "not here", "unchecked")}})

json.dump(cases, sys.stdout, indent=1, ensure_ascii=False)
"#;

/// [`EXPORTS`] with the private deck's name in place.
fn exports(deck: &str) -> String {
    EXPORTS.replace("@DECK@", deck)
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    Sha256::digest(bytes)
        .iter()
        .fold(String::new(), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

fn run(cmd: &mut Command, what: &str) -> Result<Vec<u8>, String> {
    let out = cmd
        .output()
        .map_err(|e| format!("vectors: could not run {what}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "vectors: {what} failed:\n{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(out.stdout)
}

/// Wrap captured cases with the source's hash and write them. The cases are
/// written as the driver printed them: reparsing would reorder object keys,
/// and the order of some keys (a custom card's stats) is part of the result.
fn write(out: &Path, source_bytes: &[u8], from: &str, captured: &[u8]) -> Result<usize, String> {
    let cases: serde_json::Value = serde_json::from_slice(captured)
        .map_err(|e| format!("vectors: {from} printed something that is not JSON: {e}"))?;
    let n = cases.as_array().map_or(0, Vec::len);
    let raw = String::from_utf8_lossy(captured);
    let text = format!(
        "{{\n\"from\": {},\n\"source_sha256\": \"{}\",\n\"cases\": {}\n}}\n",
        serde_json::Value::from(from),
        sha256_hex(source_bytes),
        raw.trim()
    );
    std::fs::write(out, text).map_err(|e| format!("vectors: {}: {e}", out.display()))?;
    Ok(n)
}

/// Capture both vector files: `lens.json` for `foremain.wasm` and `fun.json`
/// for `foremain fun`'s core, under the repository `root`.
pub fn capture(lens: &Path, fun: &Path, deck: &str, root: &Path) -> Result<String, String> {
    if deck.is_empty() || !deck.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Err(format!(
            "vectors: --deck {deck:?}: give the private deck's name, letters, digits and _ only"
        ));
    }
    let tmp = std::env::temp_dir().join(format!("foremain-vectors-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let result = capture_in(&tmp, lens, fun, deck, root);
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

fn capture_in(
    tmp: &Path,
    lens: &Path,
    fun: &Path,
    deck: &str,
    root: &Path,
) -> Result<String, String> {
    let tsx = std::fs::read(lens).map_err(|e| format!("vectors: {}: {e}", lens.display()))?;
    let mut copy = tsx.clone();
    copy.extend_from_slice(exports(deck).as_bytes());
    let file = |name: &str, body: &[u8]| -> Result<PathBuf, String> {
        let p = tmp.join(name);
        std::fs::write(&p, body).map_err(|e| e.to_string())?;
        Ok(p)
    };
    file("register.tsx", &copy)?;
    file("claude-code.mjs", STUB.as_bytes())?;
    file("driver.mjs", LENS_DRIVER.as_bytes())?;
    run(
        Command::new("npx")
            .current_dir(tmp)
            .args(["--yes", ESBUILD, "register.tsx", "--bundle", "--format=esm"])
            .args(["--platform=node", "--alias:claude-code=./claude-code.mjs"])
            .args(["--outfile=lens.mjs", "--log-level=warning"]),
        "esbuild (npx)",
    )?;
    let lens_out = run(
        Command::new("node")
            .current_dir(tmp)
            .env("FOREMAIN_VECTORS_DECK", deck)
            .arg("driver.mjs"),
        "node driver.mjs",
    )?;
    let py = file("driver.py", FUN_DRIVER.as_bytes())?;
    let fun_bytes = std::fs::read(fun).map_err(|e| format!("vectors: {}: {e}", fun.display()))?;
    let fun_out = run(
        Command::new("python3")
            .arg("-I")
            .arg(&py)
            .arg(fun)
            .arg(deck),
        "python3 driver.py",
    )?;
    let n_lens = write(
        &root.join("crates/foremain-wasm/tests/vectors/lens.json"),
        &tsx,
        "today's lens hooks/register.tsx",
        &lens_out,
    )?;
    let n_fun = write(
        &root.join("crates/foremain-core/tests/fixtures/fun.json"),
        &fun_bytes,
        "today's fun",
        &fun_out,
    )?;
    Ok(format!(
        "vectors: {n_lens} lens cases and {n_fun} fun cases written under {}",
        root.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_name_the_given_deck() {
        let e = exports("deckb");
        assert!(e.contains("deckbCard as customFace"));
        assert!(!e.contains("@DECK@"));
    }

    #[test]
    fn capture_refuses_a_deck_name_that_is_not_a_word() {
        let p = Path::new("/nonexistent");
        for bad in ["", "a b", "x'y", "a/b"] {
            let err = capture(p, p, bad, p).unwrap_err();
            assert!(err.contains("--deck"), "{bad:?}: {err}");
        }
    }
}
