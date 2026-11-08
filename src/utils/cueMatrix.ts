// The crosspoint matrix of a cue in the inspector (Audio / Video and Mic cues): channels →
// outputs of the bus's patch, its output levels, editing and reset.
import { computed } from 'vue'
import { cueMatrix } from '../model/matrix'
import type { Crosspoints } from '../types'
import { t } from '../i18n'

/** names of a file's channels: mono, L / R for stereo, numbers otherwise */
export function channelLabels(n: number): string[] {
  if (n === 1) return [t('matrix.mono')]
  if (n === 2) return ['L', 'R']
  return Array.from({ length: n }, (_, i) => String(i + 1))
}

/** output numbers 1 … n */
export const outputLabels = (n: number): string[] => Array.from({ length: n }, (_, i) => String(i + 1))

/**
 * `cue`: the cue whose matrix is edited; `channels`: how many channels feed it (the file's,
 * the input's); `outputs`: outputs of the patch of its bus
 */
export function useCueMatrix(cue: () => { matrix: Crosspoints; outLevels: number[] }, channels: () => number, outputs: () => number) {
  const colLabels = computed(() => outputLabels(outputs()))
  const shownMatrix = computed(() => cueMatrix({ fileChannels: channels(), matrix: cue().matrix }, outputs()))
  const shownLevels = computed(() => colLabels.value.map((_, i) => cue().outLevels[i] ?? 0))
  function setMatrix(m: Crosspoints) {
    cue().matrix = m
  }
  function setLevels(l: number[]) {
    cue().outLevels = l
  }
  function resetMatrix() {
    const c = cue()
    c.matrix = []
    c.outLevels = []
  }
  return { colLabels, shownMatrix, shownLevels, setMatrix, setLevels, resetMatrix }
}
