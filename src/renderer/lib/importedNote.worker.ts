import { sanitizeImportedNote } from './importedNote'

/** 入れ子が深すぎて解析できないメモは、無害化できないものとして扱う */
function sanitize(note: string): string | null {
  try {
    return sanitizeImportedNote(note)
  } catch {
    return null
  }
}

self.onmessage = ({ data }: MessageEvent<string>) => {
  self.postMessage(sanitize(data))
}
