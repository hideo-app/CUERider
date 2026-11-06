import type { CueType } from '../types'

export const TYPE_ICON: Record<CueType, string> = {
  audio: '♪',
  video: '▶',
  text: 'T',
  group: '▣',
  fade: '◢',
  start: '⏵',
  stop: '■',
  pause: '❚❚',
  load: '⤓',
  reset: '↺',
  devamp: '⤼',
  goto: '↪',
  target: '◎',
  arm: '◉',
  disarm: '⊘',
  wait: '⏱',
  memo: '✎',
  network: '⇄',
  midi: '🎛',
}
