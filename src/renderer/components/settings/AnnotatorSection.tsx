import { useEffect, useId, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { LuExternalLink, LuFolderOpen } from 'react-icons/lu'
import { useApp } from '../../contexts/AppContext'
import { type AnnotatorView, tauriApi } from '../../lib/tauriApi'
import { cn } from '../../lib/utils'
import { Button } from '../ui/button'
import { AnnotatorTransfer } from './AnnotatorTransfer'
import { errorDetail, errorKind } from './annotatorErrors'

const STORES = [
  {
    name: 'annotator.chromeStore',
    url: 'https://chromewebstore.google.com/detail/notyra-annotator/giefmemidngfoliglekdfaimacebdjii',
  },
  {
    name: 'annotator.edgeStore',
    url: 'https://microsoftedge.microsoft.com/addons/detail/bcmdeeflhonooodhlcamfldinokahhej',
  },
] as const

/** ブラウザー拡張機能（Notyra Annotator）との連携の設定 */
export function AnnotatorSection() {
  const { t } = useTranslation()
  const { settings } = useApp()
  const titleId = useId()
  const descriptionId = useId()
  const [view, setView] = useState<AnnotatorView | null>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const mounted = useRef(true)

  const run = async (action: () => Promise<AnnotatorView | null>) => {
    setBusy(true)
    setError(null)
    try {
      const next = await action()
      if (mounted.current && next) setView(next)
    } catch (e) {
      if (mounted.current)
        setError(
          errorKind(e) === 'outOfScope'
            ? t('annotator.folderOutOfScope')
            : t('annotator.failed', { message: errorDetail(e) })
        )
    } finally {
      if (mounted.current) setBusy(false)
    }
  }

  useEffect(() => {
    mounted.current = true
    void run(async () => tauriApi.annotator.getState())
    return () => {
      mounted.current = false
    }
  }, [])

  const chooseFolder = () =>
    run(async () => {
      const folder = await tauriApi.markdown.selectRootFolder()
      if (!folder) return null
      const roots = settings.rootFolders.map(root => root.path)
      return tauriApi.annotator.setFolder(roots, folder)
    })

  const openStore = async (url: string) => {
    setError(null)
    const opened = await tauriApi.shell.openExternal(url)
    if (mounted.current && !opened) setError(t('annotator.openFailed', { url }))
  }

  const enabled = view?.enabled ?? false
  const inactive = busy || !view || view.needsMove

  let status: string | null = null
  if (view?.needsMove) status = t('annotator.needsMove')
  else if (view?.enabled)
    status = view.running ? t('annotator.running') : t('annotator.notRunning')

  return (
    <section aria-labelledby={titleId} className="flex flex-col gap-4">
      <div className="flex items-start justify-between gap-4">
        <div className="flex flex-col gap-1">
          <h3 className="text-sm font-medium" id={titleId}>
            {t('annotator.title')}
          </h3>
          <p className="text-xs text-muted-foreground" id={descriptionId}>
            {t('annotator.description')}
          </p>
        </div>
        <button
          aria-checked={enabled}
          aria-describedby={descriptionId}
          aria-label={t('annotator.toggle')}
          className={cn(
            'relative inline-flex h-5 w-9 shrink-0 items-center rounded-full transition-colors',
            'outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2',
            'disabled:cursor-not-allowed disabled:opacity-50',
            enabled ? 'bg-primary' : 'bg-muted-foreground/30'
          )}
          disabled={inactive}
          onClick={() =>
            void run(() => tauriApi.annotator.setEnabled(!enabled))
          }
          role="switch"
          type="button"
        >
          <span
            aria-hidden="true"
            className={cn(
              'pointer-events-none block size-4 rounded-full bg-background shadow transition-transform',
              enabled ? 'translate-x-4.5' : 'translate-x-0.5'
            )}
          />
        </button>
      </div>

      {status && (
        <p className="text-xs text-muted-foreground" role="status">
          {status}
        </p>
      )}

      {view && !view.needsMove && (
        <div className="flex flex-col gap-2">
          <h4 className="text-xs font-medium">{t('annotator.extension')}</h4>
          <p className="text-xs text-muted-foreground">
            {t('annotator.extensionDescription')}
          </p>
          <div className="flex flex-wrap gap-2">
            {STORES.map(({ name, url }) => (
              <Button
                key={name}
                onClick={() => void openStore(url)}
                size="sm"
                variant="secondary"
              >
                <LuExternalLink size={14} />
                {t(name)}
              </Button>
            ))}
          </div>
        </div>
      )}

      {view && !view.needsMove && (
        <div className="flex flex-col gap-2">
          <h4 className="text-xs font-medium">{t('annotator.folder')}</h4>
          <p className="text-xs text-muted-foreground break-all">
            {view.folder ?? t('annotator.folderUnset')}
          </p>
          {view.folder && !view.folderAvailable && (
            <p className="text-xs text-destructive" role="alert">
              {t('annotator.folderMissing')}
            </p>
          )}
          <div>
            <Button
              disabled={inactive}
              onClick={() => void chooseFolder()}
              size="sm"
              variant="secondary"
            >
              <LuFolderOpen size={14} />
              {t('annotator.chooseFolder')}
            </Button>
          </div>
        </div>
      )}

      {view && !view.needsMove && (
        <AnnotatorTransfer disabled={inactive || !view.folderAvailable} />
      )}

      {error && (
        <p
          className="text-xs text-destructive whitespace-pre-line"
          role="alert"
        >
          {error}
        </p>
      )}
    </section>
  )
}
