import * as fc from 'fast-check'
import matter from 'gray-matter'
import { describe, expect, it } from 'vitest'
import { toYamlString } from '@/renderer/utils/frontMatter'

const read = (value: string) =>
  matter(`---\ntitle: ${toYamlString(value)}\n---\n`).data.title

describe('toYamlString', () => {
  it('普通の題名は引用符を付けない', () => {
    expect(toYamlString('New Title')).toBe('New Title')
    expect(toYamlString('会議メモ')).toBe('会議メモ')
  })

  it.each(['A: B', 'a #b', '2024', 'true', 'No', '- x', '[a]', '', ' a ', '"q"'])(
    '%j を同じ文字列として読み戻せる',
    value => expect(read(value)).toBe(value)
  )

  it('任意の文字列を読み戻せる', () => {
    fc.assert(
      fc.property(fc.string(), value => {
        expect(read(value)).toBe(value)
      })
    )
  })
})
