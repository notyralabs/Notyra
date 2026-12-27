/**
 * 標準の mermaid パッケージ (v13) では別プラグインになった機能が、
 * アプリで使うパッケージでは引き続き描画できることを実ライブラリで検証する
 */
import { describe, expect, it } from 'vitest'
import mermaid from '@mermaid-js/mermaid-max'

describe('mermaid のオプション機能', () => {
  it.each([
    ['数式', 'flowchart LR\nA["$$x^2$$"]-->B'],
    ['ELK レイアウト', '---\nconfig:\n  layout: elk\n---\nflowchart LR\nA-->B'],
    ['手書き風', '---\nconfig:\n  look: handDrawn\n---\nflowchart LR\nA-->B'],
  ])('%s が警告なしで描画される', async (_name, diagram) => {
    mermaid.initialize({ startOnLoad: false, securityLevel: 'loose' })
    const { svg, warnings } = await mermaid.render('feature-test', diagram)

    expect(warnings ?? []).toEqual([])
    expect(svg).toContain('<svg')
    expect(svg).not.toContain('$$')
  })
})
