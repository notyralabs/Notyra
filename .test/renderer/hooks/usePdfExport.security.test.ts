import { describe, expect, it } from 'vitest'
import { buildHtmlDocument } from '@/renderer/hooks/usePdfExport'

const parse = (html: string) =>
  new DOMParser().parseFromString(html, 'text/html')

describe('エクスポートする HTML', () => {
  it('ノートの内容より前に、スクリプトとフォーム送信を禁止する CSP を置く', () => {
    const doc = parse(buildHtmlDocument('<p>a</p>', false, 'title'))
    const meta = doc.head.querySelector(
      'meta[http-equiv="Content-Security-Policy"]'
    )
    const csp = meta?.getAttribute('content') ?? ''
    for (const directive of [
      'script-src',
      'connect-src',
      'frame-src',
      'object-src',
      'form-action',
      'base-uri',
    ])
      expect(csp).toContain(`${directive} 'none'`)
    expect(csp).not.toContain('img-src')
    expect(doc.head.children[1]).toBe(meta)
  })

  it('題名を HTML として解釈しない', () => {
    const doc = parse(
      buildHtmlDocument('', false, '</title><script>x()</script>')
    )
    expect(doc.title).toBe('</title><script>x()</script>')
    expect(doc.querySelector('script')).toBeNull()
  })
})
