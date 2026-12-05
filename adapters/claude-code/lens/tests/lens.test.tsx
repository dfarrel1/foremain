import { expect, test } from 'claude-code/testing'

const HOME = '/h'
const PACK = JSON.stringify({
  kind: 'custom',
  items: [{ name: 'Unit 7', rarity: 'rare', stats: { grit: 7 }, ability: 'Holds the line.' }],
})

// The engine beneath the mod: a home directory with one pack, no fun switch file, and the calls the
// mod makes answered as a session would.
function engine(on: any, files: Record<string, string>, placed: string[]) {
  on('env.get', (_: any, e: any) => ({ value: e.name === 'HOME' ? HOME : undefined }))
  on('fs.read', (_: any, e: any) => (e.path in files ? { value: files[e.path] } : { deny: `${e.path}: ENOENT` }))
  on('fs.exists', (_: any, e: any) => ({ value: e.path in files }))
  on('fs.list', (_: any, e: any) => ({
    value: Object.keys(files)
      .filter(p => p.startsWith(`${e.path}/`))
      .map(p => ({ name: p.slice(e.path.length + 1), path: p, type: 'file' })),
  }))
  on('fs.write', (_: any, e: any) => {
    files[e.path] = String(e.data ?? e.content ?? '')
    return { value: {} }
  })
  on('fs.remove', (_: any, e: any) => {
    delete files[e.path]
    return { value: {} }
  })
  const store: Record<string, unknown> = {}
  on('store.get', (_: any, e: any) => ({ value: store[e.key] }))
  on('store.set', (_: any, e: any) => {
    store[e.key] = e.value
    return { value: {} }
  })
  on('command.run', () => ({}))
  on('clock.every', () => ({ value: {} }))
  on('command.register', (_: any, e: any) => ({ value: { command: e.name } }))
  on('ui.place', (_: any, e: any) => {
    placed.push(e.id)
    return { value: { isPlaced: true } }
  })
  on('session.start', (_: any, e: any) => ({ cwd: e.cwd }))
  on('tool.call', (_: any, e: any) => (e.command === 'false' ? { result: {}, isError: true, text: 'error: exit 1' } : { result: {}, text: 'ok' }))
}

const placedView = (id: string, surface: 'terminal' | 'desktop') => ({
  plugin: 'foremain-lens',
  surface,
  component: 'Placed',
  props: { plugin: 'foremain-lens', id },
}) as any

test('each tool call is a timed step, its label from foremain.wasm', async ($, on) => {
  const placed: string[] = []
  engine(on, {}, placed)
  await $.session.start({ cwd: '/', surface: 'terminal', isInteractive: true })
  await $.tool.call({ tool: 'Bash', command: 'cargo test -p foremain' })
  await $.tool.call({ tool: 'Bash', command: 'false' })
  expect(placed.length).toBe(2)
  for (const surface of ['terminal', 'desktop'] as const) {
    const ui = await $.ui.mount(placedView(placed[0]!, surface))
    expect((await ui.find({ type: 'Text', text: /✓/ }))?.text).toMatch(/cargo test -p foremain/)
    await ui.unmount()
    const bad = await $.ui.mount(placedView(placed[1]!, surface))
    expect((await bad.find({ type: 'Text', text: /✗/ }))?.text).toMatch(/false/)
    expect((await bad.find({ type: 'Text', text: /error: exit 1/ }))).toBeTruthy()
    await bad.unmount()
  }
})

test('/fun shows a card from the packs in a dotted frame, and /nofun turns cards off', async ($, on) => {
  const placed: string[] = []
  const files: Record<string, string> = { [`${HOME}/.config/fun/packs/units.json`]: PACK, [`${HOME}/.config/fun/off`]: '' }
  engine(on, files, placed)
  await $.session.start({ cwd: '/', surface: 'terminal', isInteractive: true })
  await $.command.run({ command: 'fun', args: 'custom' } as any)
  expect(`${HOME}/.config/fun/off` in files).toBe(false)
  expect(placed.length).toBe(1)
  const ui = await $.ui.mount(placedView(placed[0]!, 'terminal'))
  expect((await ui.find({ type: 'Text', text: /Unit 7/ }))?.text).toMatch(/┊ Unit 7/)
  expect((await ui.find({ type: 'Text', text: /grit/ }))?.text).toMatch(/▰▰▰▰▰▰▰▱▱▱ 7/)
  expect((await ui.find({ type: 'Text', text: /custom card/ }))).toBeTruthy()
  await ui.unmount()
  await $.command.run({ command: 'nofun', args: '' } as any)
  expect(`${HOME}/.config/fun/off` in files).toBe(true)
})

test('/lens off stops step cards', async ($, on) => {
  const placed: string[] = []
  engine(on, {}, placed)
  await $.session.start({ cwd: '/', surface: 'terminal', isInteractive: true })
  await $.command.run({ command: 'lens', args: 'off' } as any)
  await $.tool.call({ tool: 'Read', file_path: '/w/a.rs' })
  expect(placed.length).toBe(0)
  await $.command.run({ command: 'lens', args: 'watch' } as any)
  await $.tool.call({ tool: 'Read', file_path: '/w/a.rs' })
  expect(placed.length).toBe(1)
})

test('profane mind cards need fun.max_tier in config.yaml', async ($, on) => {
  const placed: string[] = []
  const spicy = JSON.stringify({ kind: 'mind', items: [{ who: 'W', source: 'S', quote: 'a spicy line', tier: 'spicy' }] })
  const files: Record<string, string> = { [`${HOME}/.config/fun/packs/m.json`]: spicy }
  engine(on, files, placed)
  await $.session.start({ cwd: '/', surface: 'terminal', isInteractive: true })
  await $.command.run({ command: 'fun', args: 'mind' } as any)
  expect(placed.length).toBe(0)
  files[`${HOME}/.config/foremain/config.yaml`] = 'fun:\n  max_tier: scorching\n'
  await $.command.run({ command: 'fun', args: 'mind' } as any)
  expect(placed.length).toBe(1)
})
