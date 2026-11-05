/**
 * Minimal i18n: flat keys, `{name}` placeholders, reactive locale.
 * Default = operating-system language (Italian if it starts with "it", otherwise English);
 * the user can force a language in Settings (stored per machine, not in the show).
 */
import { computed, ref, watch } from 'vue'
import it from './it'
import en from './en'

export type MessageKey = keyof typeof it
export type Messages = Record<MessageKey, string>
export type Locale = 'it' | 'en'
export type LocalePref = 'auto' | Locale

const dictionaries: Record<Locale, Messages> = { it, en }
const PREF_KEY = 'cuerider.locale'

export function systemLocale(): Locale {
  const langs = typeof navigator !== 'undefined' ? [...(navigator.languages ?? []), navigator.language] : []
  return (langs.find(Boolean) ?? 'en').toLowerCase().startsWith('it') ? 'it' : 'en'
}

function loadPref(): LocalePref {
  try {
    const v = localStorage.getItem(PREF_KEY)
    if (v === 'it' || v === 'en' || v === 'auto') return v
  } catch {
    /* storage unavailable */
  }
  return 'auto'
}

export const localePref = ref<LocalePref>(loadPref())
export const locale = computed<Locale>(() => (localePref.value === 'auto' ? systemLocale() : localePref.value))

watch(
  locale,
  (l) => {
    if (typeof document !== 'undefined') document.documentElement.lang = l
  },
  { immediate: true },
)
watch(localePref, (v) => {
  try {
    localStorage.setItem(PREF_KEY, v)
  } catch {
    /* ignore */
  }
})

/** translate; reading `locale` makes templates re-render when the language changes */
export function t(key: MessageKey, params?: Record<string, string | number>): string {
  const msg = dictionaries[locale.value][key] ?? it[key] ?? key
  if (!params) return msg
  return msg.replace(/\{(\w+)\}/g, (_, k) => (k in params ? String(params[k]) : `{${k}}`))
}

/** BCP-47 tag for Intl APIs (clock, numbers) */
export const intlLocale = computed(() => (locale.value === 'it' ? 'it-IT' : 'en-GB'))
