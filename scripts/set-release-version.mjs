/**
 * リリースタグのバージョンを、ビルドが参照するファイルへ反映する
 *   node scripts/set-release-version.mjs v4.0.4
 */
import { readFile, writeFile } from 'node:fs/promises'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'

const ROOT = fileURLToPath(new URL('..', import.meta.url))
const FILES = ['package.json', 'src-tauri/tauri.conf.json']

const tag = process.argv[2] ?? ''
if (!/^v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.test(tag)) {
  throw new Error(`Release tag must be vX.Y.Z, got "${tag}"`)
}
const version = tag.slice(1)

for (const file of FILES) {
  const path = join(ROOT, file)
  const source = await readFile(path, 'utf8')
  const current = JSON.parse(source).version
  const updated = source.replace(`"version": "${current}"`, `"version": "${version}"`)
  if (JSON.parse(updated).version !== version) {
    throw new Error(`${file}: could not update version ${current}`)
  }
  await writeFile(path, updated)
  console.log(`${file}: ${current} -> ${version}`)
}
