import { cleanup, fireEvent, screen, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { AnnotatorTransfer } from '@/renderer/components/settings/AnnotatorTransfer'
import { FakeWorker } from '../../../helpers/fake-worker'
import { renderWithProviders } from '../../../helpers/test-app-provider'

const api = vi.hoisted(() => ({
  listPages: vi.fn(),
  exportPages: vi.fn(),
  openImport: vi.fn(),
  importPages: vi.fn(),
}))
vi.mock('@/renderer/lib/tauriApi', () => ({
  tauriApi: { annotator: api, platform: 'Win32' },
}))

const render = (disabled = false) =>
  renderWithProviders(<AnnotatorTransfer disabled={disabled} />, {
    settings: { language: 'en' } as never,
  })
const click = (name: RegExp) =>
  fireEvent.click(screen.getByRole('button', { name }))

const PAGES = [
  { path: 'C:/n/a.md', title: 'A', url: 'https://e.example/a?token=x', count: 2 },
  { path: 'C:/n/b.md', title: 'b.pdf', url: null, count: 1 },
]
const REQUEST = {
  token: 7,
  pages: [
    {
      file: 'a.md',
      title: '<b>A</b>',
      url: 'https://e.example/a',
      notes: ['<img src=x>', '', '```\nopen'],
      unreadable: 2,
      extraText: true,
    },
  ],
  problems: [{ file: 'c.md', problem: 'notAnnotations' }],
}

describe('AnnotatorTransfer', () => {
  beforeEach(() => {
    for (const mock of Object.values(api)) mock.mockReset()
    FakeWorker.install()
  })
  afterEach(() => {
    cleanup()
    vi.unstubAllGlobals()
  })

  it('リンク先を見せてから、選んだものだけを書き出す', async () => {
    api.listPages.mockResolvedValue(PAGES)
    api.exportPages.mockResolvedValueOnce(null).mockResolvedValueOnce('D:/x.md')
    render()
    click(/^Export…/)
    expect(
      await screen.findByText('https://e.example/a?token=x')
    ).toBeInTheDocument()
    expect(screen.getAllByText(/sign-in/)).toHaveLength(1)
    expect(screen.getByRole('button', { name: 'Export 0 file(s)…' })).toBeDisabled()

    fireEvent.click(screen.getByRole('checkbox', { name: /b\.pdf/ }))
    click(/^Export 1 file/)
    // 取り消したときは、選び直せるように開いたままにする
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'Export 1 file(s)…' })).toBeEnabled()
    )
    expect(api.exportPages).toHaveBeenCalledWith(['C:/n/b.md'])
    click(/^Export 1 file/)
    expect(await screen.findByText(/D:\/x\.md/)).toBeInTheDocument()
  })

  it('書き出すメモがなければ知らせる', async () => {
    api.listPages.mockResolvedValue([])
    render()
    click(/^Export…/)
    expect(await screen.findByText(/no notes to export/)).toBeInTheDocument()
    expect(screen.queryByRole('dialog')).toBeNull()
  })

  it('確認してから、無害化した内容を取り込む', async () => {
    api.openImport.mockResolvedValue(REQUEST)
    api.importPages.mockResolvedValue({ added: 2, skipped: 1, keptBoth: 1 })
    render()
    click(/^Import…/)
    const dialog = await screen.findByRole('dialog')
    expect(dialog).toHaveTextContent('<b>A</b>')
    expect(dialog).toHaveTextContent('c.md: This is not a Notyra Annotator')
    expect(dialog).toHaveTextContent('invalid: 2')
    expect(dialog).toHaveTextContent('Text outside the notes')
    expect(dialog.querySelector('img, b')).toBeNull()
    expect(api.importPages).not.toHaveBeenCalled()

    click(/^Import 3/)
    expect(await screen.findByText(/Added: 2/)).toBeInTheDocument()
    const [token, notes] = api.importPages.mock.calls[0]
    expect(token).toBe(7)
    expect(notes[0].map((note: { text: string }) => note.text)).toEqual([
      '&lt;img src=x>',
      '',
      null,
    ])
    expect(new Set(notes[0].map((note: { newId: string }) => note.newId)).size).toBe(3)
  })

  it('取り込めるメモがなければ実行できず、やめると何も保存しない', async () => {
    api.openImport.mockResolvedValue({ ...REQUEST, pages: [] })
    render()
    click(/^Import…/)
    await screen.findByRole('dialog')
    expect(screen.getByRole('button', { name: 'Import 0' })).toBeDisabled()
    click(/^Cancel/)
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
    expect(api.importPages).not.toHaveBeenCalled()
  })

  it('失敗した理由を表示する', async () => {
    api.openImport.mockRejectedValue({ kind: 'io', message: 'denied' })
    render()
    click(/^Import…/)
    expect(await screen.findByRole('alert')).toHaveTextContent('denied')
  })

  it('保存先がなければ操作できない', () => {
    render(true)
    expect(screen.getByRole('button', { name: /^Export…/ })).toBeDisabled()
    expect(screen.getByRole('button', { name: /^Import…/ })).toBeDisabled()
  })
})
