// Which engine plays a media cue's sound: the desktop (native) one when it can, else Web Audio.
// One rule for the transport (which voice to make) and the warnings (plugins play only in the
// native engine).
import type { MediaCue } from '../types'
import { isLocalPath } from './paths'

/** video files whose sound the native engine decodes (MP4 / QuickTime with AAC, ALAC, MP3…) */
export const NATIVE_VIDEO = /\.(mp4|m4v|mov)$/i

/** a speed change that keeps the pitch: only the media element (Web Audio engine) does it */
export function keepsPitchAtRate(c: Pick<MediaCue, 'preservePitch' | 'rate'>): boolean {
  return !!c.preservePitch && (c.rate || 1) !== 1
}

/** the native engine plays this cue's sound (`nativeAvailable`: the desktop app's engine runs) */
export function playsNative(c: Pick<MediaCue, 'type' | 'file' | 'preservePitch' | 'rate'>, nativeAvailable: boolean): boolean {
  if (!nativeAvailable || !isLocalPath(c.file) || keepsPitchAtRate(c)) return false
  return c.type === 'audio' || NATIVE_VIDEO.test(c.file)
}
