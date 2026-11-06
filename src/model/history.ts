/**
 * Snapshot-based undo/redo. The owner calls `record(json)` (debounced) after edits;
 * `undo()` / `redo()` return the snapshot to restore, or null.
 */
export class History {
  private undoStack: string[] = []
  private redoStack: string[] = []
  private current: string
  private readonly limit: number

  constructor(initial: string, limit = 200) {
    this.current = initial
    this.limit = limit
  }

  /** start over (new / opened show) */
  reset(json: string) {
    this.current = json
    this.undoStack = []
    this.redoStack = []
  }

  /** store a new state; ignored if nothing changed */
  record(json: string) {
    if (json === this.current) return
    this.undoStack.push(this.current)
    if (this.undoStack.length > this.limit) this.undoStack.shift()
    this.current = json
    this.redoStack = []
  }

  undo(): string | null {
    const prev = this.undoStack.pop()
    if (prev === undefined) return null
    this.redoStack.push(this.current)
    this.current = prev
    return prev
  }

  redo(): string | null {
    const next = this.redoStack.pop()
    if (next === undefined) return null
    this.undoStack.push(this.current)
    this.current = next
    return next
  }

  get canUndo() {
    return this.undoStack.length > 0
  }
  get canRedo() {
    return this.redoStack.length > 0
  }
}
