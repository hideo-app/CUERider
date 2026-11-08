// Names of effects and EQ bands as the interface shows them (effects chain, EQ, Fade cues).
import type { FxSlot } from '../types'
import { t, type MessageKey } from '../i18n'

/** a slot's name: the plugin's own, else the built-in effect's */
export function fxSlotLabel(s: FxSlot): string {
  return s.kind === 'clap' ? (s.clap?.name ?? 'CLAP') : t(`fx.kind.${s.kind}` as MessageKey)
}

/** an EQ band's name ("hp", "p2" …) */
export function eqBandLabel(band: string): string {
  if (band.startsWith('p')) return t('fx.band.peak', { n: Number(band.slice(1)) })
  return t(`fx.band.${band}` as MessageKey)
}
