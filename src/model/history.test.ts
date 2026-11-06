import { describe, expect, it } from 'vitest'
import { History } from './history'

describe('History', () => {
  it('undoes and redoes in order', () => {
    const h = new History('a')
    h.record('b')
    h.record('c')
    expect(h.undo()).toBe('b')
    expect(h.undo()).toBe('a')
    expect(h.undo()).toBeNull()
    expect(h.redo()).toBe('b')
    expect(h.redo()).toBe('c')
    expect(h.redo()).toBeNull()
  })

  it('drops the redo branch after a new edit and ignores no-op records', () => {
    const h = new History('a')
    h.record('b')
    h.undo()
    h.record('a')
    expect(h.canRedo).toBe(true)
    h.record('x')
    expect(h.canRedo).toBe(false)
    expect(h.undo()).toBe('a')
  })

  it('respects the limit', () => {
    const h = new History('0', 2)
    for (const s of ['1', '2', '3']) h.record(s)
    expect(h.undo()).toBe('2')
    expect(h.undo()).toBe('1')
    expect(h.undo()).toBeNull()
  })
})
