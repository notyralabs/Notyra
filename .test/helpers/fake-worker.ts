import { vi } from 'vitest'
import { sanitizeImportedNote } from '@/renderer/lib/importedNote'

/** jsdom にない Worker の代わり。メモの無害化を、同じスレッドで行う */
export class FakeWorker {
  static readonly HANGS = 'hangs'
  static readonly FAILS = 'fails'
  static started: FakeWorker[] = []

  static install() {
    FakeWorker.started = []
    vi.stubGlobal('Worker', FakeWorker)
  }

  onmessage?: (event: { data: string | null }) => void
  onerror?: (event: { message: string }) => void
  terminated = false

  constructor() {
    FakeWorker.started.push(this)
  }

  postMessage(note: string) {
    if (note === FakeWorker.HANGS) return
    queueMicrotask(() => {
      if (note === FakeWorker.FAILS) this.onerror?.({ message: 'broken' })
      else this.onmessage?.({ data: sanitizeImportedNote(note) })
    })
  }

  terminate() {
    this.terminated = true
  }
}
