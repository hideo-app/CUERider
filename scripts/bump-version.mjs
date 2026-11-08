// Sets the program's version everywhere it is written:
//   npm run bump -- patch | minor | major | 1.4.0
// package.json (the source), src-tauri/tauri.conf.json (installer, About), src-tauri/Cargo.toml
// and Cargo.lock (the Rust crate). Nothing is committed or tagged: that stays a person's call.
import { readFileSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const file = (p) => join(root, p)
const SEMVER = /^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/

const pkg = JSON.parse(readFileSync(file('package.json'), 'utf8'))
const current = pkg.version
const arg = (process.argv[2] ?? '').trim()

function next(v, kind) {
  const [maj, min, pat] = v.split('-')[0].split('.').map(Number)
  if (kind === 'major') return `${maj + 1}.0.0`
  if (kind === 'minor') return `${maj}.${min + 1}.0`
  if (kind === 'patch') return `${maj}.${min}.${pat + 1}`
  return null
}

const version = next(current, arg) ?? arg.replace(/^v/i, '')
if (!SEMVER.test(version)) {
  console.error(`usage: npm run bump -- patch | minor | major | x.y.z   (now ${current})`)
  process.exit(1)
}

/** every file checked first, then written: a file that does not match leaves all of them as they were */
const edits = []

/** replaces exactly one match in a text file, keeping everything else (line endings too) */
function replaceOnce(path, re, to) {
  const text = readFileSync(file(path), 'utf8')
  const hits = text.match(new RegExp(re.source, re.flags.includes('g') ? re.flags : re.flags + 'g'))
  if (!hits || hits.length !== 1) {
    console.error(`${path}: expected one version line, found ${hits?.length ?? 0} (nothing was changed)`)
    process.exit(1)
  }
  edits.push([path, text.replace(re, to)])
}

replaceOnce('package.json', /("version":\s*")[^"]+(")/, `$1${version}$2`)
replaceOnce('src-tauri/tauri.conf.json', /("version":\s*")[^"]+(")/, `$1${version}$2`)
// the [package] version: the first `version =` line of Cargo.toml
replaceOnce('src-tauri/Cargo.toml', /^(\[package\][^[]*?\nversion\s*=\s*")[^"]+(")/m, `$1${version}$2`)
replaceOnce('src-tauri/Cargo.lock', /(\[\[package\]\]\r?\nname = "cuerider"\r?\nversion = ")[^"]+(")/, `$1${version}$2`)
for (const [path, text] of edits) writeFileSync(file(path), text)

console.log(`CueRider ${current} → ${version}`)
