import { describe, expect, it } from 'vitest'
import { cleanOpts, downloadedName, formatBytes, isOnlyUrls, optsTag, parseUrls, siteOf } from './webMedia'
import { validateCue } from '../model/validate'
import { createCue } from '../model/factory'
import type { AudioCue } from '../types'

describe('media from web pages', () => {
  it('finds the links in a pasted text', () => {
    const text = 'https://www.youtube.com/watch?v=abc\n  https://www.tiktok.com/@a/video/1, https://youtu.be/x).\nhttps://www.youtube.com/watch?v=abc'
    expect(parseUrls(text)).toEqual(['https://www.youtube.com/watch?v=abc', 'https://www.tiktok.com/@a/video/1', 'https://youtu.be/x'])
    expect(parseUrls('no links here')).toEqual([])
  })

  it('tells links from cues and other text when pasting', () => {
    expect(isOnlyUrls(' https://youtu.be/x \n https://instagram.com/reel/y ')).toBe(true)
    expect(isOnlyUrls('see https://youtu.be/x')).toBe(false)
    expect(isOnlyUrls('{"cues":[]}')).toBe(false)
    expect(isOnlyUrls('')).toBe(false)
  })

  it('knows the sites that need hints', () => {
    expect(siteOf('https://youtu.be/x')).toBe('youtube')
    expect(siteOf('https://m.youtube.com/watch?v=x')).toBe('youtube')
    expect(siteOf('https://www.instagram.com/stories/a/1/')).toBe('instagram')
    expect(siteOf('https://vm.tiktok.com/xyz/')).toBe('tiktok')
    expect(siteOf('https://notyoutube.com/x')).toBe('other')
    expect(siteOf('not a link')).toBe('other')
  })

  it('names a downloaded file after its title', () => {
    expect(downloadedName({ title: 'A/B: "live"', id: 'x', path: 'C:\\cache\\Youtube\\x.a.m4a' })).toBe('A_B_ _live_.m4a')
    expect(downloadedName({ title: '', id: 'x1', path: '/c/x1.v.mp4' })).toBe('x1.mp4')
    expect(formatBytes(1536 * 1024)).toBe('1.5 MB')
  })

  it('keeps only the options that change a download, and names them in the file', () => {
    expect(cleanOpts(undefined, 'video')).toBeUndefined()
    expect(cleanOpts({ from: 0, to: 0, precise: true, sponsorBlock: false }, 'video')).toBeUndefined()
    // an end before the start, a quality for audio: left out
    expect(cleanOpts({ from: 20, to: 10, maxHeight: 720 }, 'audio')).toEqual({ from: 20 })
    expect(cleanOpts({ from: 30, to: 150.54, precise: true, maxHeight: 0, sponsorBlock: true }, 'video')).toEqual({ from: 30, to: 150.54, precise: true, maxHeight: 0, sponsorBlock: true })
    expect(optsTag(undefined)).toBe('')
    expect(optsTag({ from: 30, to: 150.54, precise: true, maxHeight: 720, sponsorBlock: true })).toBe('s30-150.5_k_h720_sb')
    expect(optsTag({ from: 12 })).toBe('s12-end')
    expect(optsTag({ maxHeight: 0 })).toBe('h0')
  })

  it('reports cues waiting for their download, and lost downloads', () => {
    const ctx = { findCue: () => null, missingFiles: new Set(['C:\\cache\\x.a.m4a']) }
    const cue = createCue('audio', '1', () => 'Audio') as AudioCue
    cue.webSource = { url: 'https://youtu.be/x', site: '', id: '', title: '' }
    expect(validateCue(cue, null, ctx, new Map()).map((i) => i.key)).toEqual(['warn.webPending'])
    cue.file = 'C:\\cache\\x.a.m4a'
    expect(validateCue(cue, null, ctx, new Map()).map((i) => i.key)).toEqual(['warn.webMissing'])
    // a story cannot come back: a plain missing file
    cue.webSource.ephemeral = true
    expect(validateCue(cue, null, ctx, new Map()).map((i) => i.key)).toEqual(['warn.fileMissing'])
  })
})
