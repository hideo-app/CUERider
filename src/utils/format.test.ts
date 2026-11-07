import { describe, expect, it } from 'vitest'
import { isImageFile, isVideoFile } from './format'

describe('media files', () => {
  it('takes still pictures as Video cue files', () => {
    expect(isImageFile('C:\logo.PNG')).toBe(true)
    expect(isImageFile('http://x/a%20b.jpeg?v=2')).toBe(true)
    expect(isImageFile('clip.mp4')).toBe(false)
    expect(isVideoFile('logo.webp')).toBe(true)
    expect(isVideoFile('clip.mov')).toBe(true)
    expect(isVideoFile('song.mp3')).toBe(false)
  })
})
