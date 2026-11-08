import { describe, expect, it } from 'vitest'
import { CART_BUS, QUEUE_BUS, resolveBus } from './types'

const settings = { buses: { queue: {}, cart: {}, b3: {} } } as never

describe('resolveBus', () => {
  it('keeps a bus the show has', () => {
    expect(resolveBus('b3', { bus: 'queue', kind: 'list' }, settings)).toBe('b3')
  })
  it('auto / embed / unknown buses fall back to the list', () => {
    for (const own of ['auto', 'embed', 'gone', undefined]) expect(resolveBus(own, { bus: 'b3', kind: 'list' }, settings)).toBe('b3')
  })
  it("then to the default of the list's kind", () => {
    expect(resolveBus('auto', { bus: 'gone', kind: 'cart' }, settings)).toBe(CART_BUS)
    expect(resolveBus('auto', { bus: 'gone', kind: 'list' }, settings)).toBe(QUEUE_BUS)
    expect(resolveBus('auto', null, settings)).toBe(QUEUE_BUS)
  })
})
