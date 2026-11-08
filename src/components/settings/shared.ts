// What several Settings sections share.
import type { BusId } from '../../types'
import { t, type MessageKey } from '../../i18n'

/** a CueRider plugin (OBS, DAW): in the app, installed from the Settings */
export interface PluginStatus {
  available: boolean
  obsFound: boolean
  installed: boolean
  current: boolean
  path: string
}

/** what an empty bus name field stands for */
export function busPlaceholder(id: BusId, i: number): string {
  return ['queue', 'cart', 'bus2', 'bus3', 'bus4'].includes(id) ? t(`bus.${id}` as MessageKey) : t('bus.generic', { n: i + 1 })
}

const BUS_HINT: Partial<Record<BusId, MessageKey>> = { queue: 'settings.queueHint', cart: 'settings.cartHint' }
export function busHint(id: BusId): string {
  const k = BUS_HINT[id]
  return k ? t(k) : ''
}

/** the effects dialog of a bus or an input (opened by the Settings, over them) */
export interface FxDialogTarget {
  owner: string
  target: { effects?: import('../../types').FxSlot[] }
  title: string
}
