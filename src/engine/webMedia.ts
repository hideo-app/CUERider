/**
 * Media from web pages (YouTube, Instagram, TikTok… whatever yt-dlp reads), desktop app.
 *
 * The operator's own yt-dlp (never bundled: it must stay up to date, and downloading is
 * their call) downloads into a cache folder (src-tauri/src/webmedia.rs). A cue keeps the
 * page's link (MediaCue.webSource): files no open show has used for some days are removed
 * from the cache, and a show that needs them again downloads them again by itself. Stories
 * (gone from the site after a day) are kept until removed by hand.
 *
 * Settings are kept on this computer (localStorage), not in the show: the tools, the
 * cookies and the cache folder belong to the machine.
 */
import { reactive, watch } from 'vue'
import { isTauri, tauriInvoke } from '../platform'
import { isMediaCue, type MediaCue, type WebOptions, type WebSource } from '../types'
import { t } from '../i18n'
import type { useShowStore } from '../stores/show'

type ShowStore = ReturnType<typeof useShowStore>
export type WebKind = 'audio' | 'video'

export interface WebMediaConfig {
  /** '' = found on this computer (PATH, winget) */
  ytdlp: string
  ffmpeg: string
  /** '' = the app's data folder */
  dir: string
  /** files unused for this many days leave the cache (0 = never) */
  days: number
  /** 'app': signed in inside CueRider (its sign-in window, src-tauri/src/weblogin.rs); 'file': a cookies.txt */
  cookies: 'app' | 'file'
  cookieFile: string
  /** highest video height downloaded (0 = best) */
  maxHeight: number
  /** what the import dialog proposed last */
  lastKind: WebKind
}

export const WEB_DEFAULTS: WebMediaConfig = {
  ytdlp: '',
  ffmpeg: '',
  dir: '',
  days: 30,
  cookies: 'app',
  cookieFile: '',
  maxHeight: 1080,
  lastKind: 'audio',
}

export const VIDEO_HEIGHTS = [720, 1080, 1440, 2160, 0]

export interface WebTools {
  ytdlp: string
  ytdlpVersion: string
  ffmpeg: string
}

export interface Downloaded {
  path: string
  title: string
  id: string
  site: string
  url: string
  duration: number
  hasVideo: boolean
  ephemeral: boolean
}

export interface CacheInfo {
  dir: string
  files: number
  bytes: number
  pinned: number
  removed: number
  freed: number
}

export interface WebJob {
  id: string
  url: string
  kind: WebKind
  /** optsTag of its options */
  tag: string
  state: 'queued' | 'running'
  percent: number
}

const KEY = 'cuerider.webmedia'

function load(): WebMediaConfig {
  try {
    const v = JSON.parse(localStorage.getItem(KEY) ?? 'null') as Partial<WebMediaConfig> | null
    if (v && typeof v === 'object') {
      const out = { ...WEB_DEFAULTS, ...v }
      // earlier versions also read a browser's cookies, or none: now CueRider's own sign-in
      if (out.cookies !== 'file') out.cookies = 'app'
      // settings earlier versions had and no longer use
      delete (out as Partial<WebMediaConfig> & { browser?: string }).browser
      delete (out as Partial<WebMediaConfig> & { autoRedownload?: boolean }).autoRedownload
      return out
    }
  } catch {
    /* storage unavailable */
  }
  return { ...WEB_DEFAULTS }
}

export const webMedia = reactive({
  config: load(),
  /** null = not checked yet */
  tools: null as WebTools | null,
  /** the app's own cache folder (when config.dir is '') */
  defaultDir: '',
  jobs: [] as WebJob[],
  /** sites signed in to in CueRider's sign-in window (LOGIN_SITES keys); null = not checked yet */
  signedIn: null as string[] | null,
  /** the import dialog: links to propose, and the cue whose file they replace */
  dialog: null as null | { text: string; cueId?: string; cart?: { listId: string; at: { r: number; c: number } } },
})

watch(
  () => webMedia.config,
  (v) => {
    try {
      localStorage.setItem(KEY, JSON.stringify(v))
    } catch {
      /* storage unavailable */
    }
  },
  { deep: true },
)

export const cacheDir = () => webMedia.config.dir || webMedia.defaultDir

// ---------- links ----------

/** the web addresses in a pasted text (one per line, or separated by spaces), without repeats */
export function parseUrls(text: string): string[] {
  const out: string[] = []
  for (const m of text.matchAll(/https?:\/\/[^\s<>"']+/gi)) {
    const u = m[0].replace(/[),.;]+$/, '')
    if (!out.includes(u)) out.push(u)
  }
  return out
}

/** a text that is only links (pasting it imports them, it is not cues) */
export function isOnlyUrls(text: string): boolean {
  const rest = text.replace(/https?:\/\/[^\s<>"']+/gi, '').trim()
  return !rest && parseUrls(text).length > 0
}

/** the site a link is on, to give hints before downloading */
export function siteOf(url: string): 'youtube' | 'instagram' | 'tiktok' | 'other' {
  const h = (() => {
    try {
      return new URL(url).hostname.toLowerCase()
    } catch {
      return ''
    }
  })()
  if (/(^|\.)(youtube\.com|youtu\.be)$/.test(h)) return 'youtube'
  if (/(^|\.)instagram\.com$/.test(h)) return 'instagram'
  if (/(^|\.)tiktok\.com$/.test(h)) return 'tiktok'
  return 'other'
}

/** the kind of file a cue needs */
export const kindOf = (c: MediaCue): WebKind => (c.type === 'video' ? 'video' : 'audio')

// ---------- options ----------

const secs = (v: number) => String(Math.round(v * 10) / 10)

/** only what changes the download: undefined when nothing does */
export function cleanOpts(o: WebOptions | undefined, kind: WebKind): WebOptions | undefined {
  if (!o) return undefined
  const out: WebOptions = {}
  const from = o.from && o.from > 0 ? o.from : 0
  const to = o.to && o.to > from ? o.to : 0
  if (from) out.from = from
  if (to) out.to = to
  if ((from || to) && o.precise) out.precise = true
  if (kind === 'video' && o.maxHeight !== undefined && o.maxHeight >= 0) out.maxHeight = o.maxHeight
  if (o.sponsorBlock) out.sponsorBlock = true
  return Object.keys(out).length ? out : undefined
}

/**
 * the options in a file name ('' = none): "s30-150_k_h720_sb". The same link downloaded with
 * other options is another file in the cache
 */
export function optsTag(o: WebOptions | undefined): string {
  if (!o) return ''
  const parts: string[] = []
  if (o.from || o.to) parts.push(`s${secs(o.from ?? 0)}-${o.to ? secs(o.to) : 'end'}`)
  if (o.precise) parts.push('k')
  if (o.maxHeight !== undefined) parts.push(`h${o.maxHeight}`)
  if (o.sponsorBlock) parts.push('sb')
  return parts.join('_')
}

/** "Title.m4a": the name shown for a downloaded file */
export function downloadedName(d: Pick<Downloaded, 'title' | 'path' | 'id'>): string {
  const ext = d.path.match(/\.[a-z0-9]+$/i)?.[0] ?? ''
  const title = (d.title || d.id).replace(/[<>:"/\\|?*\u0000-\u001f]/g, '_').trim()
  return title + ext
}

/** "1.2 GB" */
export function formatBytes(n: number): string {
  if (n < 1024 * 1024) return `${Math.round(n / 1024)} KB`
  if (n < 1024 * 1024 * 1024) return `${(n / 1024 / 1024).toFixed(1)} MB`
  return `${(n / 1024 / 1024 / 1024).toFixed(2)} GB`
}

// ---------- the desktop side ----------

export async function checkTools(): Promise<WebTools | null> {
  if (!isTauri) return null
  const c = webMedia.config
  webMedia.tools = await tauriInvoke<WebTools>('webmedia_tools', { ytdlp: c.ytdlp, ffmpeg: c.ffmpeg }).catch(() => null)
  if (!webMedia.defaultDir) webMedia.defaultDir = await tauriInvoke<string>('webmedia_default_dir').catch(() => '')
  return webMedia.tools
}

async function cookiesArg(url: string, job: string): Promise<string> {
  const c = webMedia.config
  if (c.cookies === 'app') {
    // the sign-in window's cookies for this site, written for this download only (removed when
    // it is done). Not read: the download stops here, it never goes on as if signed out
    const r = await tauriInvoke<{ path: string; count: number; signedIn: string[] }>('web_login_export', { url, job }).catch((e) => {
      throw new Error(t('web.loginReadFailed', { error: String(e) }))
    })
    webMedia.signedIn = r.signedIn
    loginKnown = true
    return r.count ? `file:${r.path}` : ''
  }
  if (c.cookies === 'file' && c.cookieFile) return `file:${c.cookieFile}`
  return ''
}

export async function cacheInfo(): Promise<CacheInfo | null> {
  if (!isTauri) return null
  return tauriInvoke<CacheInfo>('webmedia_info', { dir: webMedia.config.dir }).catch(() => null)
}

/** files of the open show in the cache: never removed while it is open */
function showFiles(show: ShowStore): string[] {
  return [...new Set(show.allCues.filter((c): c is MediaCue => isMediaCue(c) && !!c.webSource && !!c.file).map((c) => c.file))]
}

/** expiry (or `all`: everything the open show does not use, stories too) */
export async function cleanCache(show: ShowStore, all = false): Promise<CacheInfo | null> {
  if (!isTauri) return null
  return tauriInvoke<CacheInfo>('webmedia_cleanup', { dir: webMedia.config.dir, days: Math.max(0, Math.round(webMedia.config.days)), keep: showFiles(show), all }).catch(() => null)
}

/** sites the sign-in window offers */
export const LOGIN_SITES = [
  { key: 'instagram', name: 'Instagram', url: 'https://www.instagram.com/accounts/login/' },
  { key: 'tiktok', name: 'TikTok', url: 'https://www.tiktok.com/login' },
  { key: 'youtube', name: 'YouTube', url: 'https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fwww.youtube.com%2F' },
]

/**
 * the sign-ins are read again only when they may have changed: while the sign-in window is
 * open (reading it then is cheap), and once after it closes. With it closed a read builds a
 * hidden browser window, so opening the settings or focusing the app does not
 */
let loginWindowOpen = false
let loginKnown = false
let closedListening = false
async function listenLoginClosed() {
  if (closedListening) return
  closedListening = true
  const { listen } = await import('@tauri-apps/api/event')
  await listen('web-login-closed', () => {
    loginWindowOpen = false
    loginKnown = false
    void refreshLogin()
  })
}

/** opens CueRider's sign-in window on a site */
export async function openLogin(url: string) {
  await listenLoginClosed()
  await tauriInvoke('web_login_open', { url, title: t('web.loginTitle') })
  loginWindowOpen = true
}

/** signs out of every site in the sign-in window */
export async function clearLogin() {
  await tauriInvoke('web_login_clear')
  webMedia.signedIn = []
  loginKnown = true
}

/** which sites the sign-in window is signed in to (src-tauri/src/weblogin.rs) */
export async function refreshLogin() {
  if (!isTauri || (loginKnown && !loginWindowOpen)) return
  const sites = await tauriInvoke<string[]>('web_login_status').catch(() => null)
  if (sites) {
    webMedia.signedIn = sites
    loginKnown = true
  }
}

// ---------- downloads: one at a time ----------

const pending = new Map<string, Promise<Downloaded>>()
let chain: Promise<unknown> = Promise.resolve()
let progressListening = false
let jobSeq = 0

async function listenProgress() {
  if (progressListening) return
  progressListening = true
  const { listen } = await import('@tauri-apps/api/event')
  await listen<{ job: string; percent: number }>('webmedia-progress', (e) => {
    const j = webMedia.jobs.find((x) => x.id === e.payload.job)
    if (j) j.percent = e.payload.percent
  })
}

const jobKey = (url: string, kind: WebKind, opts?: WebOptions) => `${kind}|${optsTag(opts)}|${url}`

/** downloads a page's media (or finds it in the cache); the same link asked twice shares one job */
export function download(url: string, kind: WebKind, opts?: WebOptions): Promise<Downloaded> {
  const key = jobKey(url, kind, opts)
  const running = pending.get(key)
  if (running) return running
  const tag = optsTag(opts)
  const job: WebJob = reactive({ id: `w${Date.now().toString(36)}${jobSeq++}`, url, kind, tag, state: 'queued', percent: 0 })
  webMedia.jobs.push(job)
  const p = chain
    .catch(() => {})
    .then(async () => {
      if (!webMedia.jobs.includes(job)) throw new Error('cancelled') // cancelled while queued
      await listenProgress()
      if (!webMedia.tools) await checkTools()
      if (!webMedia.tools?.ytdlp) throw new Error(t('web.noYtdlp'))
      job.state = 'running'
      const c = webMedia.config
      try {
        return await tauriInvoke<Downloaded>('webmedia_download', {
          req: { job: job.id, url, kind, ytdlp: c.ytdlp, ffmpeg: c.ffmpeg, dir: c.dir, cookies: await cookiesArg(url, job.id), maxHeight: c.maxHeight, ytdlpVersion: webMedia.tools?.ytdlpVersion ?? '', opts: opts ?? {}, tag },
        })
      } finally {
        if (c.cookies === 'app') await tauriInvoke('web_login_discard', { job: job.id }).catch(() => {})
      }
    })
    .finally(() => {
      pending.delete(key)
      const i = webMedia.jobs.indexOf(job)
      if (i >= 0) webMedia.jobs.splice(i, 1)
    })
  chain = p
  pending.set(key, p)
  return p
}

export function jobFor(url: string, kind: WebKind, opts?: WebOptions): WebJob | undefined {
  const tag = optsTag(opts)
  return webMedia.jobs.find((j) => j.url === url && j.kind === kind && j.tag === tag)
}

/** the download a cue is waiting for */
export const jobOfCue = (c: MediaCue): WebJob | undefined => (c.webSource ? jobFor(c.webSource.url, kindOf(c), cleanOpts(c.webSource.opts, kindOf(c))) : undefined)

export async function cancel(job: WebJob) {
  const i = webMedia.jobs.indexOf(job)
  if (job.state === 'queued' && i >= 0) webMedia.jobs.splice(i, 1)
  else await tauriInvoke('webmedia_cancel', { job: job.id }).catch(() => {})
}

// ---------- cues ----------

/** links that failed this session: not tried again by themselves (the operator can) */
const failed = reactive(new Map<string, string>())
export const failureOf = (c: MediaCue) => (c.webSource ? failed.get(jobKey(c.webSource.url, kindOf(c), cleanOpts(c.webSource.opts, kindOf(c)))) : undefined)

/** the downloaded file into every cue on that link and kind */
function apply(show: ShowStore, url: string, kind: WebKind, d: Downloaded, opts?: WebOptions) {
  const tag = optsTag(opts)
  for (const c of show.allCues)
    if (isMediaCue(c) && c.webSource && kindOf(c) === kind && optsTag(cleanOpts(c.webSource.opts, kind)) === tag && (c.webSource.url === url || (c.webSource.id === d.id && c.webSource.site === d.site))) {
      const source: WebSource = { url: d.url || url, site: d.site, id: d.id, title: d.title, ...(d.ephemeral ? { ephemeral: true } : {}), ...(opts ? { opts: { ...opts } } : {}) }
      const placeholder = !c.file && c.name === url.replace(/^https?:\/\/(www\.)?/i, '')
      c.webSource = source
      if (c.file !== d.path) void show.setCueFile(c, { file: d.path, name: downloadedName(d) })
      if (placeholder && d.title) c.name = d.title
      if (kind === 'video' && !d.hasVideo) show.lastInfo = t('web.noPicture', { name: d.title || url })
    }
  if (d.ephemeral) show.lastInfo = t('web.ephemeral', { name: d.title || url })
}

/** downloads the media of a cue (the import, "Download again") */
export async function fetchFor(show: ShowStore, cue: MediaCue): Promise<boolean> {
  const src = cue.webSource
  if (!src || !isTauri) return false
  const kind = kindOf(cue)
  const opts = cleanOpts(src.opts, kind)
  const key = jobKey(src.url, kind, opts)
  failed.delete(key)
  try {
    apply(show, src.url, kind, await download(src.url, kind, opts), opts)
    return true
  } catch (e) {
    const msg = String((e as Error)?.message ?? e)
    // cancelled: not started again by itself either
    failed.set(key, msg === 'cancelled' ? t('web.cancelled') : msg)
    if (msg !== 'cancelled') show.lastError = t('web.failed', { name: src.title || src.url, error: msg })
    return false
  }
}

/** imports links as new cues, or as the file of one cue */
export function importUrls(show: ShowStore, urls: string[], kind: WebKind, cueId?: string, cart?: { listId: string; at: { r: number; c: number } }, options?: WebOptions) {
  const target = cueId ? show.cueById(cueId) : null
  if (target && isMediaCue(target)) {
    const opts = cleanOpts(options, kindOf(target))
    target.webSource = { url: urls[0], site: '', id: '', title: '', ...(opts ? { opts } : {}) }
    void fetchFor(show, target)
    return
  }
  const opts = cleanOpts(options, kind)
  for (const c of show.addWebCues(urls, kind, cart)) {
    if (opts && c.webSource) c.webSource.opts = { ...opts }
    void fetchFor(show, c)
  }
}

/**
 * cues on a link whose file is missing: from the cache when it is there (no network). A
 * download is never tried by itself: the operator asks for it (Download again in the inspector)
 */
async function restore(show: ShowStore) {
  const cues = show.allCues.filter((c): c is MediaCue => isMediaCue(c) && !!c.webSource && (!c.file || show.missingFiles.has(c.file)))
  const seen = new Set<string>()
  for (const c of cues) {
    const src = c.webSource!
    const kind = kindOf(c)
    const opts = cleanOpts(src.opts, kind)
    const key = jobKey(src.url, kind, opts)
    if (seen.has(key) || pending.has(key) || failed.has(key)) continue
    seen.add(key)
    // already downloaded on this computer (another show, a moved cache): no network
    if (src.site && src.id) {
      const path = await tauriInvoke<string | null>('webmedia_lookup', { dir: webMedia.config.dir, site: src.site, id: src.id, kind, tag: optsTag(opts) }).catch(() => null)
      if (path) {
        apply(show, src.url, kind, { path, title: src.title, id: src.id, site: src.site, url: src.url, duration: 0, hasVideo: true, ephemeral: !!src.ephemeral }, opts)
        continue
      }
    }
  }
}

/** desktop: keeps the open show's downloads in use, expires the rest, finds missing ones in the cache */
export function startWebMedia(show: ShowStore) {
  if (!isTauri) return
  void checkTools()
  let restoring: ReturnType<typeof setTimeout> | null = null
  watch(
    () => [show.missingFiles, show.allCues.filter((c) => isMediaCue(c) && c.webSource && !c.file).length],
    () => {
      if (restoring) clearTimeout(restoring)
      restoring = setTimeout(() => void restore(show), 1500)
    },
    { immediate: true },
  )
  const touch = () => {
    const paths = showFiles(show)
    if (paths.length) void tauriInvoke('webmedia_touch', { dir: webMedia.config.dir, paths }).catch(() => {})
  }
  watch(() => showFiles(show).join('|'), touch, { immediate: true })
  setInterval(touch, 30 * 60 * 1000)
  // expiry: shortly after start (the show is open by then), then every few hours
  setTimeout(() => void cleanCache(show), 2 * 60 * 1000)
  setInterval(() => void cleanCache(show), 6 * 3600 * 1000)
}
