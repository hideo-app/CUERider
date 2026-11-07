/** Network triggers (QLab): an OSC message or a plain UDP string that starts a cue. */
import { reactive } from 'vue'
import type { NetworkTrigger } from '../types'

export type NetArg = string | number | boolean | null

export interface NetMessage {
  address: string
  args: NetArg[]
  /** a plain UDP datagram (not OSC): its text */
  text?: string
}

/** OSC args as typed, "1 2.5 hello \"two words\"" → [1, 2.5, "hello", "two words"] */
export function parseOscArgs(s: string): (string | number)[] {
  const out: (string | number)[] = []
  const re = /"([^"]*)"|(\S+)/g
  let m: RegExpExecArray | null
  while ((m = re.exec(s))) {
    if (m[1] !== undefined) out.push(m[1])
    else out.push(/^-?\d+$/.test(m[2]) ? parseInt(m[2], 10) : /^-?\d*\.\d+$/.test(m[2]) ? parseFloat(m[2]) : m[2])
  }
  return out
}

/** an argument as typed against one received: numbers by value (1 = 1.0), the rest as text */
function argMatches(want: string | number, got: NetArg | undefined): boolean {
  if (got === undefined) return false
  if (typeof want === 'number') return Number(got) === want
  return String(got) === want
}

/** the last message received (the inspector's "Learn") */
export const netState = reactive<{ last: NetMessage | null }>({ last: null })

/** a trigger set to `m` */
export function learnedTrigger(m: NetMessage): Pick<NetworkTrigger, 'kind' | 'address' | 'args'> {
  if (m.text !== undefined) return { kind: 'udp', address: m.text.trim(), args: '' }
  return { kind: 'osc', address: m.address, args: m.args.map((a) => (typeof a === 'string' && /\s|^$/.test(a) ? `"${a}"` : String(a))).join(' ') }
}

/** how a message reads in the inspector */
export function describeNet(m: NetMessage): string {
  return m.text !== undefined ? `UDP "${m.text.trim()}"` : [m.address, ...m.args.map(String)].join(' ')
}

export function networkMatches(t: NetworkTrigger | undefined, m: NetMessage): boolean {
  if (!t?.enabled) return false
  const want = t.address.trim()
  if (!want) return false
  if (t.kind === 'udp') return m.text !== undefined && m.text.trim() === want
  if (m.text !== undefined || m.address !== want) return false
  const args = parseOscArgs(t.args)
  return !args.length || (args.length === m.args.length && args.every((a, i) => argMatches(a, m.args[i])))
}
