// Video geometry (QLab): where a video's or a text's picture goes, the same on every output
// (see src-tauri/src/video/geometry.rs, which does the same on the native outputs).
// x / y: % of the canvas; scale: times the fitted size; rotation: degrees clockwise;
// crop: % of the picture cut from each side; layer: higher above.

export interface Crop {
  l: number
  r: number
  t: number
  b: number
}

export interface Geometry {
  x: number
  y: number
  scale: number
  /** separate vertical scale (aspect unlocked); missing = `scale` */
  scaleY?: number
  rotation: number
  crop: Crop
  layer: number
}

/** what a Fade cue moves (relative: added, scale multiplied) */
export interface GeoFade {
  x?: number
  y?: number
  scale?: number
  scaleY?: number
  rotation?: number
  crop?: Crop
  /** changes at once */
  layer?: number
}

export const NO_CROP: Crop = { l: 0, r: 0, t: 0, b: 0 }
export const DEFAULT_GEOMETRY: Geometry = { x: 0, y: 0, scale: 1, rotation: 0, crop: NO_CROP, layer: 0 }

export function geometryOf(g: Geometry | undefined): Geometry {
  return g ? { ...DEFAULT_GEOMETRY, ...g, crop: { ...NO_CROP, ...g.crop } } : { ...DEFAULT_GEOMETRY, crop: { ...NO_CROP } }
}

export function isDefaultGeometry(g: Geometry | undefined): boolean {
  if (!g) return true
  const c = g.crop ?? NO_CROP
  return !g.x && !g.y && g.scale === 1 && (g.scaleY === undefined || g.scaleY === 1) && !g.rotation && !c.l && !c.r && !c.t && !c.b && !g.layer
}

const num = (v: unknown, d: number, lo: number, hi: number) => (typeof v === 'number' && Number.isFinite(v) ? Math.min(hi, Math.max(lo, v)) : d)

/** values in range (scale 0…20, crop 0…100 with something left, x / y ±400 %) */
export function cleanGeometry(raw: unknown): Geometry | undefined {
  if (!raw || typeof raw !== 'object') return undefined
  const o = raw as Record<string, unknown>
  const c = (o.crop && typeof o.crop === 'object' ? o.crop : {}) as Record<string, unknown>
  const g: Geometry = {
    x: num(o.x, 0, -400, 400),
    y: num(o.y, 0, -400, 400),
    scale: num(o.scale, 1, 0, 20),
    rotation: num(o.rotation, 0, -3600, 3600),
    crop: fitCrop({ l: num(c.l, 0, 0, 100), r: num(c.r, 0, 0, 100), t: num(c.t, 0, 0, 100), b: num(c.b, 0, 0, 100) }),
    layer: Math.round(num(o.layer, 0, 0, 99)),
  }
  if (typeof o.scaleY === 'number' && Number.isFinite(o.scaleY)) g.scaleY = num(o.scaleY, 1, 0, 20)
  return isDefaultGeometry(g) ? undefined : g
}

function fitCrop(c: Crop): Crop {
  const out = { ...c }
  if (out.l + out.r > 99) {
    const k = 99 / (out.l + out.r)
    out.l *= k
    out.r *= k
  }
  if (out.t + out.b > 99) {
    const k = 99 / (out.t + out.b)
    out.t *= k
    out.b *= k
  }
  return out
}

/** where a fade takes a geometry (as the native outputs do it) */
export function fadeGeometry(cur: Geometry, f: GeoFade, relative: boolean): Geometry {
  const g = geometryOf(cur)
  const add = (a: number, v: number) => (relative ? a + v : v)
  if (f.x !== undefined) g.x = add(g.x, f.x)
  if (f.y !== undefined) g.y = add(g.y, f.y)
  if (f.scale !== undefined) {
    const sy = g.scaleY ?? g.scale
    g.scale = relative ? g.scale * f.scale : f.scale
    if (f.scaleY === undefined) {
      if (relative) g.scaleY = sy * f.scale
      else delete g.scaleY
    }
  }
  if (f.scaleY !== undefined) g.scaleY = relative ? (g.scaleY ?? g.scale) * f.scaleY : f.scaleY
  if (f.rotation !== undefined) g.rotation = add(g.rotation, f.rotation)
  if (f.crop) g.crop = { l: add(g.crop.l, f.crop.l), r: add(g.crop.r, f.crop.r), t: add(g.crop.t, f.crop.t), b: add(g.crop.b, f.crop.b) }
  const layer = f.layer !== undefined ? Math.max(0, Math.min(99, Math.round(f.layer))) : (cur.layer ?? 0)
  return { ...geometryOf(cleanGeometry({ ...g, layer: 0 }) ?? DEFAULT_GEOMETRY), layer }
}

/** a geometry as a fade that sets all of it (an edit while the cue is on air) */
export function setAll(g: Geometry | undefined): GeoFade {
  const v = geometryOf(g)
  return { x: v.x, y: v.y, scale: v.scale, scaleY: v.scaleY ?? v.scale, rotation: v.rotation, crop: { ...v.crop }, layer: v.layer }
}
