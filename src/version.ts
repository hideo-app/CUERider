/**
 * The program's version. package.json holds it; vite.config.ts builds it in, and
 * scripts/bump-version.mjs keeps src-tauri/tauri.conf.json and Cargo.toml equal to it.
 */
declare const __APP_VERSION__: string

export const APP_VERSION: string = typeof __APP_VERSION__ === 'string' ? __APP_VERSION__ : '0.0.0'

/** "1.2.10" against "1.10.0", number by number (a pre-release tag after "-" is left out): <0, 0, >0 */
export function compareVersions(a: string, b: string): number {
  const parts = (v: string) => v.trim().replace(/^v/i, '').split('-')[0].split('.').map((n) => Number.parseInt(n, 10) || 0)
  const [x, y] = [parts(a), parts(b)]
  for (let i = 0; i < Math.max(x.length, y.length); i++) {
    const d = (x[i] ?? 0) - (y[i] ?? 0)
    if (d) return d
  }
  return 0
}
