import { cleanup, fireEvent, screen, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { AnnotatorSection } from '@/renderer/components/settings/AnnotatorSection'
import type { AnnotatorView } from '@/renderer/lib/tauriApi'
import { renderWithProviders } from '../../../helpers/test-app-provider'

const api = vi.hoisted(() => ({
  getState: vi.fn(),
  setEnabled: vi.fn(),
  setFolder: vi.fn(),
  selectRootFolder: vi.fn(),
  openExternal: vi.fn(),
}))
vi.mock('@/renderer/lib/tauriApi', () => ({
  tauriApi: {
    annotator: api,
    markdown: { selectRootFolder: api.selectRootFolder },
    shell: { openExternal: api.openExternal },
    platform: 'Win32',
  },
}))

const VIEW: AnnotatorView = {
  needsMove: false,
  enabled: false,
  running: false,
  folder: null,
  folderAvailable: false,
}

const render = () =>
  renderWithProviders(<AnnotatorSection />, {
    settings: {
      language: 'en',
      rootFolders: [{ path: 'C:/notes', name: 'notes' }],
    } as never,
  })

const toggle = () => screen.getByRole('switch')

describe('AnnotatorSection', () => {
  beforeEach(() => {
    for (const mock of Object.values(api)) mock.mockReset()
    api.getState.mockResolvedValue(VIEW)
  })
  afterEach(cleanup)

  it('開いただけでは有効にせず、切り替えたときに有効にする', async () => {
    api.setEnabled.mockResolvedValue({ ...VIEW, enabled: true, running: true })
    render()
    await waitFor(() => expect(toggle()).toBeEnabled())
    expect(api.setEnabled).not.toHaveBeenCalled()

    fireEvent.click(toggle())
    await waitFor(() => expect(toggle()).toBeChecked())
    expect(api.setEnabled).toHaveBeenCalledWith(true)
    expect(screen.getByRole('status')).toBeInTheDocument()
  })

  it('失敗したときは無効のまま理由を表示する', async () => {
    api.setEnabled.mockRejectedValue({ kind: 'io', message: 'denied' })
    render()
    await waitFor(() => expect(toggle()).toBeEnabled())
    fireEvent.click(toggle())
    expect(await screen.findByRole('alert')).toHaveTextContent('denied')
    expect(toggle()).not.toBeChecked()
  })

  it('ストアのページを既定のブラウザーで開き、開けなければ URL を示す', async () => {
    api.openExternal.mockResolvedValueOnce(true).mockResolvedValueOnce(false)
    render()
    fireEvent.click(await screen.findByRole('button', { name: 'Chrome Web Store' }))
    expect(api.openExternal).toHaveBeenLastCalledWith(
      expect.stringMatching(/^https:\/\/chromewebstore\.google\.com\//)
    )
    expect(screen.queryByRole('alert')).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: 'Edge Add-ons' }))
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'https://microsoftedge.microsoft.com/addons/detail/'
    )
  })

  it('登録済みのルートとともに保存先を渡し、キャンセルでは変更しない', async () => {
    api.selectRootFolder.mockResolvedValueOnce(null)
    api.selectRootFolder.mockResolvedValueOnce('C:/notes/web')
    api.setFolder.mockResolvedValue({
      ...VIEW,
      folder: 'C:/notes/web',
      folderAvailable: true,
    })
    render()
    const button = await screen.findByRole('button', { name: /folder/i })
    await waitFor(() => expect(button).toBeEnabled())
    fireEvent.click(button)
    await waitFor(() => expect(api.selectRootFolder).toHaveBeenCalledTimes(1))
    await waitFor(() => expect(button).toBeEnabled())
    expect(api.setFolder).not.toHaveBeenCalled()

    fireEvent.click(button)
    expect(await screen.findByText('C:/notes/web')).toBeInTheDocument()
    expect(api.setFolder).toHaveBeenCalledWith(['C:/notes'], 'C:/notes/web')
  })

  it('アプリの移動が必要なときは、案内だけを表示する', async () => {
    api.getState.mockResolvedValue({ ...VIEW, needsMove: true })
    render()
    expect(await screen.findByRole('status')).toHaveTextContent('Applications')
    expect(toggle()).toBeDisabled()
    expect(screen.queryByRole('button', { name: /folder/i })).toBeNull()
  })
})
