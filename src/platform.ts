/**
 * Thin abstraction over Tauri so the UI also runs in a plain browser (npm run dev)
 * for quick development. In the browser, media files are session-only blob URLs.
 */
import { AUDIO_EXTENSIONS, VIDEO_EXTENSIONS } from './utils/format'
import { basename, isLocalPath } from './model/paths'

export const isTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window

export interface PickedFile {
  /** what we store in the show: absolute path (Tauri) or blob URL (browser) */
  file: string
  name: string
}

/** set by ensurePlatformReady(), which both entry points await before use */
let convert: ((p: string) => string) | null = null

/** Turns a stored file reference into a URL a media element can load */
export function mediaUrl(file: string): string {
  if (!file) return ''
  if (!isLocalPath(file)) return file
  if (isTauri && convert) return convert(file)
  return file
}

/** Tauri IPC call; the core API is imported lazily so the browser build never loads it */
export async function tauriInvoke<T = void>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  const { invoke } = await import('@tauri-apps/api/core')
  return invoke<T>(cmd, args)
}

export async function ensurePlatformReady(): Promise<void> {
  if (isTauri && !convert) {
    const m = await import('@tauri-apps/api/core')
    convert = m.convertFileSrc
  }
}

function browserPick(accept: string, multiple: boolean): Promise<File[]> {
  return new Promise((resolve) => {
    const input = document.createElement('input')
    input.type = 'file'
    input.accept = accept
    input.multiple = multiple
    input.onchange = () => resolve(Array.from(input.files ?? []))
    input.click()
  })
}

export async function pickMediaFiles(kind: 'audio' | 'video' | 'any', multiple = true): Promise<PickedFile[]> {
  const exts = kind === 'audio' ? AUDIO_EXTENSIONS : kind === 'video' ? VIDEO_EXTENSIONS : [...AUDIO_EXTENSIONS, ...VIDEO_EXTENSIONS]
  if (isTauri) {
    const { open } = await import('@tauri-apps/plugin-dialog')
    const res = await open({ multiple, filters: [{ name: 'Media', extensions: exts }] })
    if (!res) return []
    const paths = Array.isArray(res) ? res : [res]
    return paths.map(pathToPicked)
  }
  const files = await browserPick(exts.map((e) => '.' + e).join(','), multiple)
  return files.map(fileToPicked)
}

/** a native file path (Tauri) as a picked file */
export function pathToPicked(p: string): PickedFile {
  return { file: p, name: basename(p) }
}

export function fileToPicked(f: File): PickedFile {
  return { file: URL.createObjectURL(f), name: f.name }
}

const SHOW_FILTER = { name: 'CueRider', extensions: ['cuerider', 'json'] }

export async function saveShowFile(json: string | ((path: string) => string), currentPath: string | null, saveAs: boolean, suggestedName: string): Promise<string | null> {
  if (isTauri) {
    let path = currentPath
    if (!path || saveAs) {
      const { save } = await import('@tauri-apps/plugin-dialog')
      path = await save({ filters: [SHOW_FILTER], defaultPath: `${suggestedName}.cuerider` })
      if (!path) return null
    }
    // temp file + rename (never a half-written show), previous version kept as <show>.bak
    await tauriInvoke('save_show', { path, json: typeof json === 'string' ? json : json(path) })
    return path
  }
  if (typeof json !== 'string') json = json('')
  const blob = new Blob([json], { type: 'application/json' })
  const a = document.createElement('a')
  a.href = URL.createObjectURL(blob)
  a.download = `${suggestedName}.cuerider`
  a.click()
  setTimeout(() => URL.revokeObjectURL(a.href), 2000)
  return `${suggestedName}.cuerider`
}

/** a text file the user picks */
export async function openTextFile(filter: { name: string; extensions: string[] }): Promise<string | null> {
  if (isTauri) {
    const { open } = await import('@tauri-apps/plugin-dialog')
    const path = await open({ multiple: false, filters: [filter] })
    if (!path || Array.isArray(path)) return null
    const { readTextFile } = await import('@tauri-apps/plugin-fs')
    return readTextFile(path)
  }
  const [f] = await browserPick(filter.extensions.map((e) => '.' + e).join(','), false)
  return f ? f.text() : null
}

export async function openShowFile(): Promise<{ path: string; json: string } | null> {
  if (isTauri) {
    const { open } = await import('@tauri-apps/plugin-dialog')
    const path = await open({ multiple: false, filters: [SHOW_FILTER] })
    if (!path || Array.isArray(path)) return null
    const { readTextFile } = await import('@tauri-apps/plugin-fs')
    return { path, json: await readTextFile(path) }
  }
  const [f] = await browserPick('.cuerider,.json', false)
  if (!f) return null
  return { path: f.name, json: await f.text() }
}

/** a show file at a known path (desktop) */
export async function readShowAt(path: string): Promise<string> {
  const { readTextFile } = await import('@tauri-apps/plugin-fs')
  return readTextFile(path)
}

/** writes a show file safely (temp file + rename, previous version kept as .bak) */
export async function writeShowAt(path: string, json: string): Promise<void> {
  await tauriInvoke('save_show', { path, json })
}

/** one file of the computer (desktop), e.g. a program or a cookies file */
export async function pickFile(filters: { name: string; extensions: string[] }[] = []): Promise<string | null> {
  if (!isTauri) return null
  const { open } = await import('@tauri-apps/plugin-dialog')
  const res = await open({ multiple: false, filters })
  return typeof res === 'string' ? res : null
}

export async function pickFolder(): Promise<string | null> {
  if (!isTauri) return null
  const { open } = await import('@tauri-apps/plugin-dialog')
  const res = await open({ directory: true, multiple: false })
  return typeof res === 'string' ? res : null
}

/** file name (lower case) → paths found under `root` */
export async function findFilesIn(root: string, names: string[]): Promise<Record<string, string[]>> {
  return tauriInvoke<Record<string, string[]>>('find_files', { root, names })
}

/** copies files (desktop); `onProgress` gets (done, total, file name); returns '' or an error per job */
export async function copyMedia(jobs: { from: string; to: string }[], onProgress?: (done: number, total: number, file: string) => void): Promise<string[]> {
  const { listen } = await import('@tauri-apps/api/event')
  const un = await listen<{ done: number; total: number; file: string }>('collect-progress', (e) => onProgress?.(e.payload.done, e.payload.total, e.payload.file))
  try {
    return await tauriInvoke<string[]>('copy_media', { jobs })
  } finally {
    un()
  }
}

export async function openFolder(path: string): Promise<void> {
  if (isTauri) await tauriInvoke('open_folder', { path })
}

/** a web page in the default browser */
export async function openWebLink(url: string): Promise<void> {
  if (isTauri) await tauriInvoke('open_web_link', { url })
  else window.open(url, '_blank', 'noopener')
}

// ---------- as-run log (one file per day; localStorage in the browser) ----------
const ASRUN_KEY = 'cuerider.asrun.'

export async function asrunAppend(day: string, line: string): Promise<void> {
  if (isTauri) return tauriInvoke('asrun_append', { day, line })
  localStorage.setItem(ASRUN_KEY + day, (localStorage.getItem(ASRUN_KEY + day) ?? '') + line + '\n')
}

export async function asrunRead(day: string): Promise<string> {
  if (isTauri) return tauriInvoke<string>('asrun_read', { day })
  return localStorage.getItem(ASRUN_KEY + day) ?? ''
}

/** days with a log, newest first */
export async function asrunDays(): Promise<string[]> {
  if (isTauri) return tauriInvoke<string[]>('asrun_days')
  return Object.keys(localStorage)
    .filter((k) => k.startsWith(ASRUN_KEY))
    .map((k) => k.slice(ASRUN_KEY.length))
    .sort()
    .reverse()
}

export async function asrunFolder(): Promise<string> {
  return isTauri ? tauriInvoke<string>('asrun_folder') : ''
}

/** save a text file the operator names (desktop) or download it (browser) */
export async function saveTextFile(text: string, suggestedName: string, ext: string): Promise<boolean> {
  if (isTauri) {
    const { save } = await import('@tauri-apps/plugin-dialog')
    const path = await save({ defaultPath: suggestedName, filters: [{ name: ext.toUpperCase(), extensions: [ext] }] })
    if (!path) return false
    const { writeTextFile } = await import('@tauri-apps/plugin-fs')
    await writeTextFile(path, text)
    return true
  }
  const a = document.createElement('a')
  a.href = URL.createObjectURL(new Blob([text], { type: 'text/plain;charset=utf-8' }))
  a.download = suggestedName
  a.click()
  setTimeout(() => URL.revokeObjectURL(a.href), 2000)
  return true
}

/** `<path>.bak` (the version before the last save) as a show, if there is one */
export async function readShowBackup(path: string): Promise<{ path: string; json: string } | null> {
  if (!isTauri) return null
  const bak = await tauriInvoke<string | null>('show_backup_of', { path })
  if (!bak) return null
  const { readTextFile } = await import('@tauri-apps/plugin-fs')
  return { path: bak, json: await readTextFile(bak) }
}

const AUTOSAVE_KEY = 'cuerider.autosave'

/** the autosave record (desktop: a file in the app data folder · browser: localStorage) */
export async function writeAutosave(data: string): Promise<void> {
  if (isTauri) return tauriInvoke('autosave_write', { data })
  localStorage.setItem(AUTOSAVE_KEY, data)
}

export async function readAutosave(): Promise<string | null> {
  if (isTauri) {
    const data = await tauriInvoke<string | null>('autosave_read').catch(() => null)
    if (data) return data
    // shows autosaved by older versions (localStorage)
  }
  try {
    return localStorage.getItem(AUTOSAVE_KEY)
  } catch {
    return null
  }
}

/** a timestamped copy of the show in the backup folder (desktop only) */
export async function writeSnapshot(name: string, json: string): Promise<void> {
  if (!isTauri) return
  const d = new Date()
  const p = (n: number) => String(n).padStart(2, '0')
  const stamp = `${d.getFullYear()}${p(d.getMonth() + 1)}${p(d.getDate())}-${p(d.getHours())}${p(d.getMinutes())}${p(d.getSeconds())}`
  await tauriInvoke('snapshot_write', { stamp, name, json })
}

export async function openBackupFolder(): Promise<void> {
  if (isTauri) await tauriInvoke('open_backup_folder')
}

export async function setWindowTitle(title: string) {
  document.title = title
  if (isTauri) {
    const { getCurrentWindow } = await import('@tauri-apps/api/window')
    getCurrentWindow().setTitle(title).catch(() => {})
  }
}

/** Subscribe to OS file drops (Tauri gives real paths; browser handled by DOM events) */
export async function onNativeFileDrop(cb: (paths: string[], x: number, y: number) => void): Promise<() => void> {
  if (!isTauri) return () => {}
  const { getCurrentWebview } = await import('@tauri-apps/api/webview')
  return getCurrentWebview().onDragDropEvent((ev) => {
    if (ev.payload.type === 'drop') {
      // physical → CSS pixels
      const r = window.devicePixelRatio || 1
      cb(ev.payload.paths, ev.payload.position.x / r, ev.payload.position.y / r)
    }
  })
}

let browserOutput: Window | null = null

/**
 * Show the output window: in the app the native one ('' = a window, else full screen on
 * that screen), in the browser build a pop-up with the output page
 */
export async function openOutputWindow(target = 'window', screen = ''): Promise<void> {
  if (isTauri) {
    await tauriInvoke('video_show', { target, screen })
    return
  }
  if (browserOutput && !browserOutput.closed) return
  browserOutput = window.open('/output.html', 'cuerider-output', 'width=960,height=540')
}

/** "Save changes?" with Save / Don't save / Cancel */
export async function askSaveChanges(text: string, labels: { save: string; discard: string; cancel: string }): Promise<'save' | 'discard' | 'cancel'> {
  if (isTauri) {
    const { message } = await import('@tauri-apps/plugin-dialog')
    const r = await message(text, { title: 'CueRider', kind: 'warning', buttons: { yes: labels.save, no: labels.discard, cancel: labels.cancel } })
    if (r === 'Yes' || r === labels.save) return 'save'
    if (r === 'No' || r === labels.discard) return 'discard'
    return 'cancel'
  }
  // browser: no three-button dialog; OK = go on without saving
  return window.confirm(text) ? 'discard' : 'cancel'
}

export async function confirmDialog(message: string): Promise<boolean> {
  if (isTauri) {
    const { ask } = await import('@tauri-apps/plugin-dialog')
    return ask(message, { title: 'CueRider', kind: 'warning' })
  }
  return window.confirm(message)
}
