// Writes THIRD-PARTY-LICENSES.txt: the licenses of everything the installers contain, from the
// npm packages and the crates of the app and of its plugins. Run by the build workflow.
import { execFileSync } from 'node:child_process'
import { existsSync, readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const root = join(dirname(fileURLToPath(import.meta.url)), '..')
/** name + version → what it is and the license files in its folder */
const packages = new Map()

function licenseTexts(dir) {
  if (!existsSync(dir)) return []
  return readdirSync(dir)
    .filter((f) => /^(licen[cs]e|copying|notice|unlicense)/i.test(f) && statSync(join(dir, f)).isFile())
    .map((f) => readFileSync(join(dir, f), 'utf8').replace(/\r\n/g, '\n').trim())
}

function add(name, version, license, url, dir) {
  packages.set(`${name} ${version}`, { license: license || 'see below', url: url || '', texts: licenseTexts(dir) })
}

const lock = JSON.parse(readFileSync(join(root, 'package-lock.json'), 'utf8')).packages
for (const [path, p] of Object.entries(lock)) {
  const dir = join(root, path)
  if (!path || p.dev || !existsSync(dir)) continue
  add(path.replace(/^.*node_modules\//, ''), p.version, p.license, `https://www.npmjs.com/package/${path.replace(/^.*node_modules\//, '')}`, dir)
}

for (const crate of ['src-tauri', 'fx-host', 'obs-plugin', 'daw-plugin']) {
  const args = ['metadata', '--format-version', '1', '--locked', '--filter-platform', 'x86_64-pc-windows-msvc', '--manifest-path', join(root, crate, 'Cargo.toml')]
  for (const p of JSON.parse(execFileSync('cargo', args, { maxBuffer: 1 << 28 })).packages) {
    // the project's own crates; the vendored cpal is somebody else's
    if (!p.source && p.name !== 'cpal') continue
    add(p.name, p.version, p.license, p.repository, dirname(p.manifest_path))
  }
}

// the same text is printed once, under the first package that has it
const seen = new Map()
const out = ['CueRider contains the following third-party software.', '']
const sorted = [...packages].sort(([a], [b]) => a.localeCompare(b, 'en'))
for (const [id, p] of sorted) out.push(`${id} - ${p.license}${p.url ? ` - ${p.url}` : ''}`)
for (const [id, p] of sorted) {
  for (const text of p.texts) {
    if (seen.has(text)) seen.get(text).push(id)
    else seen.set(text, [id])
  }
}
for (const [text, ids] of seen) out.push('', '='.repeat(80), ids.join(', '), '='.repeat(80), '', text)
writeFileSync(join(root, 'THIRD-PARTY-LICENSES.txt'), out.join('\n') + '\n')

const bare = sorted.filter(([, p]) => !p.texts.length).map(([id]) => id)
console.log(`${sorted.length} packages, ${seen.size} license texts${bare.length ? `; no license file in: ${bare.join(', ')}` : ''}`)
