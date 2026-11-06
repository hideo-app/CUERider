import { describe, expect, it } from 'vitest'
import { basename, dirname, relativeTo, resolveFrom, sharedTail, uniqueName } from './paths'

describe('paths', () => {
  it('splits Windows and POSIX paths', () => {
    expect(dirname('C:\\Shows\\GR\\gr.cuerider')).toBe('C:\\Shows\\GR')
    expect(dirname('/home/a/show.cuerider')).toBe('/home/a')
    expect(basename('C:\\a\\b c.wav')).toBe('b c.wav')
  })

  it('makes paths relative to the show folder', () => {
    expect(relativeTo('C:\\Shows\\GR', 'C:\\Shows\\GR\\media\\a.wav')).toBe('media/a.wav')
    expect(relativeTo('C:\\Shows\\GR', 'C:\\Shows\\Jingle\\b.mp3')).toBe('../Jingle/b.mp3')
    expect(relativeTo('c:\\shows\\gr', 'C:\\Shows\\GR\\a.wav')).toBe('a.wav')
    expect(relativeTo('C:\\Shows', 'D:\\Music\\a.wav')).toBeNull()
    expect(relativeTo('/home/a/show', '/home/a/music/x.wav')).toBe('../music/x.wav')
    // POSIX paths are case-sensitive
    expect(relativeTo('/home/A', '/home/a/x.wav')).toBe('../a/x.wav')
  })

  it('resolves relative paths from the show folder', () => {
    expect(resolveFrom('E:\\Stick\\GR', 'media/a.wav')).toBe('E:\\Stick\\GR\\media\\a.wav')
    expect(resolveFrom('E:\\Stick\\GR', '../Jingle/b.mp3')).toBe('E:\\Stick\\Jingle\\b.mp3')
    expect(resolveFrom('/media/usb/GR', 'media/a.wav')).toBe('/media/usb/GR/media/a.wav')
  })

  it('round-trips between machines', () => {
    const rel = relativeTo('C:\\Shows\\GR', 'C:\\Shows\\GR\\media\\a.wav')!
    expect(resolveFrom('F:\\Backup\\GR', rel)).toBe('F:\\Backup\\GR\\media\\a.wav')
  })

  it('scores candidates by shared trailing folders', () => {
    expect(sharedTail('C:\\Old\\GR\\media\\a.wav', 'E:\\GR\\media\\a.wav')).toBe(3)
    expect(sharedTail('C:\\Old\\GR\\media\\a.wav', 'E:\\other\\a.wav')).toBe(1)
  })

  it('makes file names unique, ignoring case', () => {
    const taken = new Set<string>()
    expect(uniqueName('a.wav', taken)).toBe('a.wav')
    expect(uniqueName('A.wav', taken)).toBe('A (2).wav')
    expect(uniqueName('a.wav', taken)).toBe('a (3).wav')
    expect(uniqueName('README', taken)).toBe('README')
  })
})
