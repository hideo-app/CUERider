import { describe, expect, it } from 'vitest'
import { classify, remoteAllows } from './remoteRoles'

const LIVE = new Set(['level', 'sliderLevel', 'pan', 'rate', 'opacity'])

describe('remote roles', () => {
  it('classifies the QLab dictionary', () => {
    expect(classify('/go', [], LIVE)).toBe('operate')
    expect(classify('/workspace/x/go', [], LIVE)).toBe('operate')
    expect(classify('/playhead/next', [], LIVE)).toBe('operate')
    expect(classify('/playheadId', [], LIVE)).toBe('read')
    expect(classify('/playheadId', ['abc'], LIVE)).toBe('operate')
    expect(classify('/cueLists', [], LIVE)).toBe('read')
    expect(classify('/updates', [1], LIVE)).toBe('session')
    expect(classify('/cue_id/abc/start', [], LIVE)).toBe('operate')
    expect(classify('/cue_id/abc/loop', [], LIVE)).toBe('operate')
    expect(classify('/cue/1', [], LIVE)).toBe('operate')
    expect(classify('/cue/1/name', [], LIVE)).toBe('read')
    expect(classify('/cue/1/name', ['New'], LIVE)).toBe('full')
    expect(classify('/cue/1/valuesForKeys', ['["name"]'], LIVE)).toBe('read')
  })

  it('levels: reads with slot arguments, sets with a value', () => {
    expect(classify('/cue/1/level', [], LIVE)).toBe('read')
    expect(classify('/cue/1/level', [0, 1], LIVE)).toBe('read')
    expect(classify('/cue/1/level', [-6], LIVE)).toBe('operate')
    expect(classify('/cue/1/level', [0, 1, -6], LIVE)).toBe('operate')
    expect(classify('/cue/1/level/+', [3], LIVE)).toBe('operate')
    expect(classify('/cue/1/sliderLevel', [1], LIVE)).toBe('read')
    expect(classify('/cue/1/sliderLevel', [1, -3], LIVE)).toBe('operate')
    // not ridden on air: an edit of the list
    expect(classify('/cue/1/preWait', [2], LIVE)).toBe('full')
    expect(classify('/cue/1/preWait/+', [1], LIVE)).toBe('full')
  })

  it('liveLevel: the on-air level only, for an operator', () => {
    const live = new Set([...LIVE, 'liveLevel'])
    expect(classify('/cue_id/abc/liveLevel', [-6], live)).toBe('operate')
    expect(classify('/cue_id/abc/liveLevel', [], live)).toBe('read')
    expect(remoteAllows('view', '/cue_id/abc/liveLevel', [-6], live)).toBe(false)
    expect(remoteAllows('operate', '/cue_id/abc/liveLevel', [-6], live)).toBe(true)
  })

  it('a network trigger address needs full control', () => {
    expect(classify('/cuerider/jingle', [1], LIVE)).toBe('full')
    expect(remoteAllows('operate', '/cuerider/jingle', [], LIVE)).toBe(false)
    expect(remoteAllows('full', '/cuerider/jingle', [], LIVE)).toBe(true)
  })

  it('roles', () => {
    expect(remoteAllows('view', '/cueLists', [], LIVE)).toBe(true)
    expect(remoteAllows('view', '/go', [], LIVE)).toBe(false)
    expect(remoteAllows('view', '/cue/1/level', [-6], LIVE)).toBe(false)
    expect(remoteAllows('operate', '/go', [], LIVE)).toBe(true)
    expect(remoteAllows('operate', '/cue/1/level', [-6], LIVE)).toBe(true)
    expect(remoteAllows('operate', '/cue/1/name', ['x'], LIVE)).toBe(false)
    expect(remoteAllows('full', '/cue/1/name', ['x'], LIVE)).toBe(true)
    // an unknown role is a viewer
    expect(remoteAllows('admin', '/go', [], LIVE)).toBe(false)
  })
})
