import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { LuDownload, LuUpload } from 'react-icons/lu'
import { sanitizeImportedNotes } from '../../lib/importedNotes'
import {
  type AnnotatorCleanedNote,
  type AnnotatorImportRequest,
  type AnnotatorPageSummary,
  tauriApi,
} from '../../lib/tauriApi'
import { Button } from '../ui/button'
import { Dialog } from '../ui/dialog'
import { errorDetail } from './annotatorErrors'

/** 確認している間は内容を変えないので、開いたときに1回だけ無害化する */
interface PendingImport {
  request: AnnotatorImportRequest
  notes: AnnotatorCleanedNote[][]
}

function PageHeading({ title, url }: { title: string; url: string | null }) {
  const { t } = useTranslation()
  return (
    <>
      <span className="text-sm font-medium break-all">{title}</span>
      <span className="text-xs text-muted-foreground break-all">
        {url ?? t('annotator.localPdf')}
      </span>
    </>
  )
}

/** メモのファイルを他の人に渡す（エクスポート）、受け取る（インポート） */
export function AnnotatorTransfer({ disabled }: { disabled: boolean }) {
  const { t } = useTranslation()
  const [busy, setBusy] = useState(false)
  const [message, setMessage] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [pages, setPages] = useState<AnnotatorPageSummary[]>([])
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set())
  const [exporting, setExporting] = useState(false)
  const [pending, setPending] = useState<PendingImport | null>(null)
  const [importing, setImporting] = useState(false)

  const run = async (action: () => Promise<void>) => {
    setBusy(true)
    setError(null)
    setMessage(null)
    try {
      await action()
    } catch (e) {
      setError(t('annotator.transferFailed', { message: errorDetail(e) }))
    } finally {
      setBusy(false)
    }
  }

  const openExport = () =>
    run(async () => {
      const found = await tauriApi.annotator.listPages()
      if (found.length === 0) {
        setMessage(t('annotator.exportEmpty'))
        return
      }
      setPages(found)
      setSelected(new Set())
      setExporting(true)
    })

  const exportSelected = () =>
    run(async () => {
      const destination = await tauriApi.annotator.exportPages([...selected])
      if (!destination) return
      setExporting(false)
      setMessage(t('annotator.exported', { path: destination }))
    })

  const openImport = () =>
    run(async () => {
      const request = await tauriApi.annotator.openImport()
      if (!request) return
      const cleaned = await sanitizeImportedNotes(
        request.pages.flatMap(page => page.notes)
      )
      const notes = request.pages.map(page =>
        cleaned
          .splice(0, page.notes.length)
          .map(text => ({ text, newId: crypto.randomUUID() }))
      )
      setPending({ request, notes })
      setImporting(true)
    })

  const importPending = ({ request, notes }: PendingImport) =>
    run(async () => {
      // 失敗したときは、もう一度ファイルを選ぶところから行う
      setImporting(false)
      const result = await tauriApi.annotator.importPages(request.token, notes)
      setMessage(t('annotator.imported', { ...result }))
    })

  const toggle = (path: string) =>
    setSelected(current => {
      const next = new Set(current)
      if (!next.delete(path)) next.add(path)
      return next
    })

  const total = pending?.notes.flat().length ?? 0
  const allSelected = selected.size === pages.length

  return (
    <div className="flex flex-col gap-2">
      <h4 className="text-xs font-medium">{t('annotator.transfer')}</h4>
      <p className="text-xs text-muted-foreground">
        {t('annotator.transferDescription')}
      </p>
      <div className="flex gap-2">
        <Button
          disabled={disabled || busy}
          onClick={() => void openExport()}
          size="sm"
          variant="secondary"
        >
          <LuUpload size={14} />
          {t('annotator.export')}
        </Button>
        <Button
          disabled={disabled || busy}
          onClick={() => void openImport()}
          size="sm"
          variant="secondary"
        >
          <LuDownload size={14} />
          {t('annotator.import')}
        </Button>
      </div>
      {message && (
        <output className="text-xs text-muted-foreground break-all">
          {message}
        </output>
      )}
      {error && !exporting && (
        <p className="text-xs text-destructive break-all" role="alert">
          {error}
        </p>
      )}

      <Dialog
        className="max-w-xl"
        description={t('annotator.exportDescription')}
        onOpenChange={open => !busy && setExporting(open)}
        open={exporting}
        title={t('annotator.exportTitle')}
      >
        <label className="flex items-center gap-2 pb-2 text-xs">
          <input
            checked={allSelected}
            onChange={() =>
              setSelected(new Set(allSelected ? [] : pages.map(p => p.path)))
            }
            type="checkbox"
          />
          {t('annotator.selectAll')}
        </label>
        <ul className="flex max-h-[50vh] flex-col gap-3 overflow-y-auto border-y border-border py-3">
          {pages.map(page => (
            <li key={page.path}>
              <label className="flex items-start gap-2">
                <input
                  checked={selected.has(page.path)}
                  className="mt-1"
                  onChange={() => toggle(page.path)}
                  type="checkbox"
                />
                <span className="flex min-w-0 flex-col gap-0.5">
                  <PageHeading title={page.title} url={page.url} />
                  <span className="text-xs text-muted-foreground">
                    {t('annotator.noteCount', { n: page.count })}
                  </span>
                  {page.url?.includes('?') && (
                    <span className="text-xs text-destructive">
                      {t('annotator.urlParameters')}
                    </span>
                  )}
                </span>
              </label>
            </li>
          ))}
        </ul>
        {error && (
          <p className="pt-3 text-xs text-destructive break-all" role="alert">
            {error}
          </p>
        )}
        <div className="flex justify-end gap-2 pt-4">
          <Button
            disabled={busy}
            onClick={() => setExporting(false)}
            size="sm"
            variant="ghost"
          >
            {t('annotator.cancel')}
          </Button>
          <Button
            disabled={busy || selected.size === 0}
            onClick={() => void exportSelected()}
            size="sm"
          >
            {t('annotator.exportSelected', { n: selected.size })}
          </Button>
        </div>
      </Dialog>

      <Dialog
        className="max-w-xl"
        description={t('annotator.importDescription')}
        onOpenChange={open => !busy && setImporting(open)}
        open={importing}
        title={t('annotator.importTitle')}
      >
        <ul className="flex max-h-[50vh] flex-col gap-4 overflow-y-auto border-y border-border py-3">
          {pending?.request.problems.map(({ file, problem }) => (
            <li className="text-xs text-destructive break-all" key={file}>
              {file}: {t(`annotator.importProblem.${problem}`)}
            </li>
          ))}
          {pending?.request.pages.map((page, index) => (
            <li className="flex flex-col gap-0.5" key={page.file}>
              <PageHeading title={page.title} url={page.url} />
              <details className="text-xs">
                <summary className="cursor-pointer text-muted-foreground">
                  {t('annotator.noteCount', { n: page.notes.length })}
                </summary>
                <ul className="flex flex-col gap-1 py-1">
                  {page.notes.map((note, noteIndex) => (
                    <li
                      className="rounded bg-muted px-2 py-1 whitespace-pre-wrap break-all"
                      key={pending.notes[index][noteIndex].newId}
                    >
                      {note || t('annotator.highlightOnly')}
                    </li>
                  ))}
                </ul>
              </details>
              {page.unreadable > 0 && (
                <span className="text-xs text-destructive">
                  {t('annotator.unreadableNotes', { n: page.unreadable })}
                </span>
              )}
              {page.extraText && (
                <span className="text-xs text-muted-foreground">
                  {t('annotator.extraText')}
                </span>
              )}
            </li>
          ))}
        </ul>
        <div className="flex justify-end gap-2 pt-4">
          <Button onClick={() => setImporting(false)} size="sm" variant="ghost">
            {t('annotator.cancel')}
          </Button>
          <Button
            disabled={busy || total === 0}
            onClick={() => pending && void importPending(pending)}
            size="sm"
          >
            {t('annotator.importNotes', { n: total })}
          </Button>
        </div>
      </Dialog>
    </div>
  )
}
