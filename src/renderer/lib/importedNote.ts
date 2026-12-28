import { remark } from 'remark'
import remarkGfm from 'remark-gfm'
import { visit } from 'unist-util-visit'

/**
 * 他の人から受け取ったメモの Markdown を無害化する。
 *
 * プレビューは生の HTML を表示し、画像を読みに行く。受け取ったメモでは、開いただけで
 * 通信が起きたり、画面を書き換えられたりしないように、次のものを変える。
 *
 * - 生の HTML: 文字として表示する
 * - 画像: リンクにする（`\\server\x.png` のような場所を読むだけでも、外部に接続する）
 * - http / https / mailto 以外のリンクと、参照リンクの定義: 文字として表示する
 * - Mermaid: 図にせず、コードとして表示する
 *
 * プレビューと同じ解析器で調べるため、解釈の違いですり抜けることがない。
 */

const SAFE_LINK = /^(?:https?:\/\/|mailto:)/i
/** 1回の書き換えで新しい構文が現れることがあるので、なくなるまで繰り返す */
const MAX_PASSES = 20
const PROBE = 'notyra-probe'

const parser = remark().use(remarkGfm)

interface Edit {
  start: number
  end: number
  text: string
}

/** 書き換える箇所を返す。書き換え方がわからないものがあれば `null` */
function findEdits(text: string): Edit[] | null {
  const edits: Edit[] = []
  let known = true
  visit(parser.parse(text), node => {
    const start = node.position?.start.offset
    const end = node.position?.end.offset
    const source = text.slice(start, end)
    const replace = (from: string, to: string) => {
      if (start === undefined || !source.startsWith(from)) known = false
      else edits.push({ start, end: start + from.length, text: to })
    }

    if (node.type === 'html') {
      replace(source, source.replaceAll('<', '&lt;'))
    } else if (node.type === 'image' || node.type === 'imageReference') {
      // 代わりの文字がない画像は、リンクにすると見えなくなる
      if (source.startsWith('![](')) replace('![', '[image')
      else replace('!', '')
    } else if (node.type === 'definition') {
      replace('[', '\\[')
    } else if (node.type === 'link' && !SAFE_LINK.test(node.url)) {
      if (source.startsWith('<')) replace('<', '&lt;')
      else replace('[', '\\[')
    } else if (node.type === 'code' && /^mermaid$/i.test(node.lang ?? '')) {
      const fence = /^(?:`+|~+)[ \t]*/.exec(source)?.[0] ?? ''
      const lang = /^\S*/.exec(source.slice(fence.length))?.[0] ?? ''
      replace(fence + lang, `${fence}text`)
    }
  })
  return known ? edits : null
}

/** 後に続く文章が、このメモの一部（閉じていないコードブロックなど）にならないか */
function isSelfContained(text: string): boolean {
  const { children } = parser.parse(`${text}\n\n${PROBE}\n`)
  const last = children.at(-1)
  return (
    last?.type === 'paragraph' &&
    last.children.length === 1 &&
    last.children[0].type === 'text' &&
    last.children[0].value === PROBE
  )
}

/** 無害化した Markdown。無害化できないときは `null`（ただの文字として取り込む） */
export function sanitizeImportedNote(markdown: string): string | null {
  // 保存するときと同じ形に揃えてから調べる（Rust の `clean_note`）
  let text = markdown
    .replace(/\r\n?/g, '\n')
    .replace(/^\n+/, '')
    .replace(/[\s\u0085]+$/, '')
  for (let pass = 0; pass < MAX_PASSES; pass++) {
    const edits = findEdits(text)
    if (!edits) return null
    if (edits.length === 0) return isSelfContained(text) ? text : null
    for (const { start, end, text: replacement } of edits.sort(
      (a, b) => b.start - a.start
    ))
      text = text.slice(0, start) + replacement + text.slice(end)
  }
  return null
}
