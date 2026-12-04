// foremain-lens state: the cards it placed in the conversation and its mode.
export type Mode = 'watch' | 'off'
export type Step = { id: string; kind: 'step'; at: number; ok: boolean; label: string; ms: number; detail: string }
export type Art = { id: string; kind: 'art'; at: number; deck: string; art: string; caption: string; title?: string; sub?: string; stats?: [string, number][]; text?: string[]; foot?: string[] }
export type Note = { id: string; kind: 'note'; at: number; text: string }
export type Card = Step | Art | Note

declare module 'claude-code' {
  interface PluginState {
    'foremain-lens': { cards: Card[]; mode: Mode }
  }
}
