// A stable v-for key for list items that have no id of their own (slices, envelope points,
// fade targets): the same object keeps its key when the list is sorted or an item removed,
// so focus and an input's state stay on the right row (an index key moves them).
import { toRaw } from 'vue'

const keys = new WeakMap<object, number>()
let next = 1

export function objectKey(o: object): number {
  const raw = toRaw(o)
  let k = keys.get(raw)
  if (k === undefined) {
    k = next++
    keys.set(raw, k)
  }
  return k
}
