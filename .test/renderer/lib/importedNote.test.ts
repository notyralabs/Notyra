import * as fc from 'fast-check'
import { describe, expect, it } from 'vitest'
import { sanitizeImportedNote } from '@/renderer/lib/importedNote'
import { buildMarkdownProcessor } from '@/renderer/lib/markdownPipeline'

/** プレビューと同じ処理をして、危険な要素とリンクを探す */
async function problems(markdown: string): Promise<string[]> {
  const html = String(
    await buildMarkdownProcessor({ target: 'preview' }).process(markdown)
  )
  const { body } = new DOMParser().parseFromString(html, 'text/html')
  const found: string[] = []
  for (const element of body.querySelectorAll('*')) {
    const name = element.tagName.toLowerCase()
    if (
      /^(?:img|script|style|iframe|object|embed|video|audio|source|link|meta|base|form|button|textarea|math|marquee|x)$/.test(
        name
      ) ||
      element.classList.contains('mermaid-placeholder')
    )
      found.push(name)
    for (const { name: attribute, value } of element.attributes) {
      if (/^(?:on|src|style|srcdoc|action)/.test(attribute))
        found.push(attribute)
      // 脚注の行き来は、ページの中のリンクになる
      if (attribute === 'href' && !/^(?:https?:\/\/|mailto:|#)/i.test(value))
        found.push(value)
    }
  }
  return found
}

const DANGEROUS = [
  '<img src=x onerror=alert(1)>',
  '<script>alert(1)</script>',
  '<div\nonclick="a">\n\n![](x)\n\n</div>',
  '![a](//evil.example/x.png)',
  '![](\\\\\\\\evil\\\\share\\\\x.png)',
  '![a][r]\n\n[r]: file:///C:/x.png',
  '![r]\n\n[r]: https://evil.example/x.png',
  '!![a](b)',
  '[![a](b)](javascript:alert(1))',
  '[a](javascript:alert(1))',
  '[a](java&#115;cript:alert(1))',
  '[a](file:///C:/Windows)',
  '[a]( <data:text/html,x> "t")',
  '<javascript:alert(1)>',
  '[r]\n\n[r]: javascript:alert(1)',
  '> - [ ] <img src=x>\n>   ![b](c)',
  '| a |\n| - |\n| ![b](c) <img src=x> |',
  'a[^1]\n\n[^1]: ![b](c)',
  '```mermaid\ngraph TD\n```',
  '~~~ mermaid x\ngraph TD\n~~~',
  '```&#109;ermaid\ngraph TD\n```',
  '- ```mermaid\n  graph TD\n  ```',
  'xmpp:a@b.example',
]

describe('sanitizeImportedNote', () => {
  it('試験が危険な内容を見つけられる', async () => {
    expect(await problems('<img src=x>')).not.toEqual([])
    expect(await problems('![a](b)')).not.toEqual([])
    expect(await problems('[a](file:///C:/x)')).not.toEqual([])
    expect(await problems('```mermaid\na\n```')).not.toEqual([])
  })

  it.each(DANGEROUS)('危険な内容を取り除く: %j', async markdown => {
    const cleaned = sanitizeImportedNote(markdown)
    if (cleaned !== null) expect(await problems(cleaned)).toEqual([])
  })

  it.each([
    '**太字** と `code <b>` と https://e.example/?a=1&b=2',
    '- [x] 済み\n- [リンク](https://e.example/a "題")\n\n> 引用',
    '```js\nconst a = "<img src=x>"\n```',
    '| a | b |\n| - | - |\n| 1 | 2 |',
    'a < b && c > d',
    'me@e.example',
    '脚注[^1]\n\n[^1]: 説明',
    '',
  ])('普通のメモは変えない: %j', markdown => {
    expect(sanitizeImportedNote(markdown)).toBe(markdown)
  })

  it('内容がわかる形で残す', () => {
    expect(sanitizeImportedNote('<b>a</b> ![図](https://e.example/a.png)')).toBe(
      '&lt;b>a&lt;/b> [図](https://e.example/a.png)'
    )
    expect(sanitizeImportedNote('![](https://e.example/a.png)')).toBe(
      '[image](https://e.example/a.png)'
    )
    expect(sanitizeImportedNote('```mermaid\ngraph TD\n```')).toBe(
      '```text\ngraph TD\n```'
    )
  })

  it('後に続くメモを巻き込む内容は受け付けない', () => {
    expect(sanitizeImportedNote('```\na')).toBeNull()
    expect(sanitizeImportedNote('- x\n  ```\n  y\n```')).toBeNull()
  })

  it('どのように組み合わせても、続けて保存したメモに危険な内容が残らない', async () => {
    const part = fc.constantFrom(
      ...DANGEROUS,
      ...['```', '~~~', '`', '- ', '> ', '1. ', '    ', '\t', '\\', '!', '[', ']'],
      ...['(', ')', '<', '>', '<!--', '-->', '\n', '\n\n', ' ', 'a', '|', '[^1]:'],
      ...['mermaid', 'www.a.example', '<x', '&lt;', '[r]: ', '*', '"', '\u00a0']
    )
    const note = fc.array(part, { maxLength: 12 }).map(parts => parts.join(''))
    await fc.assert(
      fc.asyncProperty(note, note, async (first, second) => {
        const file = [first, second]
          .map(text => sanitizeImportedNote(text) ?? 'plain')
          .map(
            text => `<!-- begin -->\n> q\n\n${text ? `${text}\n\n` : ''}<!-- end -->\n`
          )
          .join('\n')
        expect(await problems(file)).toEqual([])
      }),
      { numRuns: 300 }
    )
  })
})
