/**
 * Waveform peaks: decoded by Rust (symphonia, streaming) in the desktop app,
 * by Web Audio in the browser (blob/http URLs) or when Rust cannot read the format.
 */
import { isTauri, mediaUrl, tauriInvoke } from '../platform'
import { isLocalPath } from '../model/paths'

export interface PeakData {
  peaks: Float32Array
  duration: number
}

const cache = new Map<string, Promise<PeakData>>()
/** files × sizes kept (~5 KB each): a long session does not keep every file it ever showed */
const MAX_CACHED = 400

async function fromRust(path: string, buckets: number): Promise<PeakData> {
  const r = await tauriInvoke<{ peaks: number[]; duration: number }>('waveform_peaks', { path, buckets })
  return { peaks: Float32Array.from(r.peaks), duration: r.duration }
}

async function fromWebAudio(url: string, buckets: number): Promise<PeakData> {
  const data = await (await fetch(url)).arrayBuffer()
  const ctx = new OfflineAudioContext(1, 1, 44100)
  const buf = await ctx.decodeAudioData(data)
  const peaks = new Float32Array(buckets)
  const per = Math.max(1, Math.floor(buf.length / buckets))
  for (let ch = 0; ch < buf.numberOfChannels; ch++) {
    const d = buf.getChannelData(ch)
    for (let b = 0; b < buckets; b++) {
      let m = 0
      const end = Math.min(d.length, (b + 1) * per)
      for (let i = b * per; i < end; i++) {
        const v = Math.abs(d[i])
        if (v > m) m = v
      }
      if (m > peaks[b]) peaks[b] = m
    }
  }
  return { peaks, duration: buf.duration }
}

export function getPeaks(file: string, buckets = 1200): Promise<PeakData> {
  const key = `${file}|${buckets}`
  let p = cache.get(key)
  if (p) {
    // most recently used last: the oldest go first when the cache is full
    cache.delete(key)
    cache.set(key, p)
    return p
  }
  const local = isTauri && isLocalPath(file)
  p = local ? fromRust(file, buckets).catch(() => fromWebAudio(mediaUrl(file), buckets)) : fromWebAudio(mediaUrl(file), buckets)
  p.catch(() => cache.delete(key))
  cache.set(key, p)
  while (cache.size > MAX_CACHED) cache.delete(cache.keys().next().value!)
  return p
}

/** which of these local files are missing (desktop app only) */
export async function missingFiles(paths: string[]): Promise<Set<string>> {
  // "/…": the dev server's own test media (public/), not a file on disk
  const local = paths.filter((p) => isLocalPath(p) && !p.startsWith('/'))
  if (!isTauri || !local.length) return new Set()
  const exists = await tauriInvoke<boolean[]>('files_exist', { paths: local })
  return new Set(local.filter((_, i) => !exists[i]))
}
