/**
 * 受け取ったメモを、画面とは別のスレッドで無害化する。
 *
 * 記号を大量に並べたメモは、解析に何十秒もかかることがある。解析は途中で止められない
 * ので、時間を過ぎたらスレッドごと止める。間に合わなかったメモは、無害化できなかった
 * ものとして `null` にする（ただの文字として取り込む）。
 */

/** 普通のメモは、上限の長さでも 1 秒かからない */
export const NOTE_LIMIT_MS = 5_000
/** 時間のかかるメモを多く並べたファイルでも、待ち時間が延び続けないようにする */
export const TOTAL_LIMIT_MS = 30_000

const startWorker = () =>
  new Worker(new URL('./importedNote.worker.ts', import.meta.url), {
    type: 'module',
  })

/** 時間を過ぎたら `undefined` */
function sanitize(
  worker: Worker,
  note: string,
  limit: number
): Promise<string | null | undefined> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => resolve(undefined), limit)
    worker.onmessage = ({ data }: MessageEvent<string | null>) => {
      clearTimeout(timer)
      resolve(data)
    }
    worker.onerror = ({ message }) => {
      clearTimeout(timer)
      reject(new Error(message || 'failed to start the worker'))
    }
    worker.postMessage(note)
  })
}

export async function sanitizeImportedNotes(
  notes: string[]
): Promise<(string | null)[]> {
  const deadline = performance.now() + TOTAL_LIMIT_MS
  const results: (string | null)[] = []
  let worker: Worker | undefined
  try {
    for (const note of notes) {
      const limit = Math.min(NOTE_LIMIT_MS, deadline - performance.now())
      if (limit <= 0) {
        results.push(null)
        continue
      }
      worker ??= startWorker()
      const result = await sanitize(worker, note, limit)
      if (result === undefined) {
        worker.terminate()
        worker = undefined
      }
      results.push(result ?? null)
    }
  } finally {
    worker?.terminate()
  }
  return results
}
