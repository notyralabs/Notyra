import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import {
  NOTE_LIMIT_MS,
  sanitizeImportedNotes,
  TOTAL_LIMIT_MS,
} from '@/renderer/lib/importedNotes'
import { FakeWorker } from '../../helpers/fake-worker'

describe('sanitizeImportedNotes', () => {
  beforeEach(() => {
    vi.useFakeTimers()
    FakeWorker.install()
  })
  afterEach(() => {
    vi.useRealTimers()
    vi.unstubAllGlobals()
  })

  it('1 つのスレッドで順番に無害化し、終わったら止める', async () => {
    expect(await sanitizeImportedNotes(['<b>', '', '```\nopen', 'a'])).toEqual([
      '&lt;b>',
      '',
      null,
      'a',
    ])
    expect(FakeWorker.started).toHaveLength(1)
    expect(FakeWorker.started[0].terminated).toBe(true)
  })

  it('終わらないメモは止めて、残りは新しいスレッドで続ける', async () => {
    const results = sanitizeImportedNotes(['a', FakeWorker.HANGS, 'b'])
    await vi.advanceTimersByTimeAsync(NOTE_LIMIT_MS)
    expect(await results).toEqual(['a', null, 'b'])
    expect(FakeWorker.started.map(worker => worker.terminated)).toEqual([true, true])
  })

  it('終わらないメモが多くても、全体の時間を超えない', async () => {
    const results = sanitizeImportedNotes([
      ...Array<string>(1000).fill(FakeWorker.HANGS),
      'a',
    ])
    await vi.advanceTimersByTimeAsync(TOTAL_LIMIT_MS)
    expect(await results).toEqual(Array(1001).fill(null))
    expect(FakeWorker.started).toHaveLength(TOTAL_LIMIT_MS / NOTE_LIMIT_MS)
  })

  it('スレッドを動かせなければ失敗とし、無害化せずに進めない', async () => {
    await expect(sanitizeImportedNotes(['a', FakeWorker.FAILS])).rejects.toThrow(
      'broken'
    )
    expect(FakeWorker.started[0].terminated).toBe(true)
  })

  it('メモがなければ、スレッドを作らない', async () => {
    expect(await sanitizeImportedNotes([])).toEqual([])
    expect(FakeWorker.started).toHaveLength(0)
  })
})
