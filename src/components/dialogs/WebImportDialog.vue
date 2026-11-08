<script setup lang="ts">
// "From a link": cues from web pages (YouTube, Instagram, TikTok…), downloaded with yt-dlp
import { computed, onMounted, ref } from 'vue'
import { useShowStore } from '../../stores/show'
import { isTauri } from '../../platform'
import { checkTools, importUrls, parseUrls, siteOf, VIDEO_HEIGHTS, webMedia, type WebKind } from '../../engine/webMedia'
import { isMediaCue } from '../../types'
import TimeInput from '../TimeInput.vue'
import { t } from '../../i18n'
import Modal from './Modal.vue'

const emit = defineEmits<{ close: []; settings: [] }>()
const show = useShowStore()

const text = ref(webMedia.dialog?.text ?? '')
const target = computed(() => {
  const c = webMedia.dialog?.cueId ? show.cueById(webMedia.dialog.cueId) : null
  return c && isMediaCue(c) ? c : null
})
const kind = ref<WebKind>(target.value ? (target.value.type === 'video' ? 'video' : 'audio') : webMedia.config.lastKind)
const urls = computed(() => parseUrls(text.value))
const sites = computed(() => new Set(urls.value.map(siteOf)))
const tools = computed(() => webMedia.tools)
const checking = ref(false)

onMounted(async () => {
  if (!isTauri) return
  checking.value = true
  await checkTools()
  checking.value = false
})

// ---------- options passed to yt-dlp (kept in the cue: a new download asks the same) ----------
const prev = target.value?.webSource?.opts
const from = ref(prev?.from ?? 0)
const to = ref(prev?.to ?? 0)
const precise = ref(!!prev?.precise)
/** -1 = this computer's setting */
const height = ref(prev?.maxHeight ?? -1)
const sponsorBlock = ref(!!prev?.sponsorBlock)
const showOpts = ref(!!prev)
const hasFfmpeg = computed(() => !!tools.value?.ffmpeg)
const heightLabel = (h: number) => (h ? `${h}p` : t('web.qualityBest'))
const partBad = computed(() => to.value > 0 && to.value <= from.value)

/** Instagram and TikTok often want a signed-in account */
const needsCookies = computed(() => webMedia.config.cookies === 'app' && (sites.value.has('instagram') || sites.value.has('tiktok')))
const canImport = computed(() => isTauri && !!tools.value?.ytdlp && urls.value.length > 0 && (!target.value || urls.value.length === 1) && !partBad.value)

function apply() {
  if (!canImport.value) return
  if (!target.value) webMedia.config.lastKind = kind.value
  const ff = hasFfmpeg.value
  const opts = {
    from: ff ? from.value : 0,
    to: ff ? to.value : 0,
    precise: ff && precise.value,
    maxHeight: height.value >= 0 ? height.value : undefined,
    sponsorBlock: ff && sponsorBlock.value,
  }
  importUrls(show, target.value ? urls.value.slice(0, 1) : urls.value, kind.value, target.value?.id, webMedia.dialog?.cart, opts)
  emit('close')
}

function openSettings() {
  emit('settings')
}
</script>

<template>
  <Modal :title="target ? t('web.replaceTitle') : t('web.title')" :width="560" @close="emit('close')">
    <p v-if="!isTauri" class="warn small">{{ t('web.desktopOnly') }}</p>
    <template v-else>
      <label class="small muted" for="web-urls">{{ target ? t('web.urlOne') : t('web.urls') }}</label>
      <textarea id="web-urls" v-model="text" rows="4" spellcheck="false" placeholder="https://www.youtube.com/watch?v=…" @keydown.ctrl.enter.prevent="apply"></textarea>

      <div class="insp-grid">
        <label>{{ t('web.kind') }}</label>
        <div class="inline">
          <label class="check"><input type="radio" value="audio" v-model="kind" :disabled="!!target" /> {{ t('web.kindAudio') }}</label>
          <label class="check"><input type="radio" value="video" v-model="kind" :disabled="!!target" /> {{ t('web.kindVideo') }}</label>
        </div>
      </div>

      <details class="opts" :open="showOpts" @toggle="showOpts = ($event.target as HTMLDetailsElement).open">
        <summary>{{ t('web.options') }}</summary>
        <div class="insp-grid">
          <label>{{ t('web.part') }}</label>
          <div class="inline">
            <span class="muted small">{{ t('web.partFrom') }}</span>
            <TimeInput v-model="from" :disabled="!hasFfmpeg" class="time" />
            <span class="muted small">{{ t('web.partTo') }}</span>
            <TimeInput v-model="to" :disabled="!hasFfmpeg" class="time" />
            <label class="check" :title="t('web.preciseHint')"><input type="checkbox" v-model="precise" :disabled="!hasFfmpeg || (!from && !to)" /> {{ t('web.precise') }}</label>
          </div>
          <template v-if="kind === 'video'">
            <label>{{ t('web.quality') }}</label>
            <select v-model.number="height">
              <option :value="-1">{{ t('web.qualityDefault', { q: heightLabel(webMedia.config.maxHeight) }) }}</option>
              <option v-for="h in VIDEO_HEIGHTS" :key="h" :value="h">{{ heightLabel(h) }}</option>
            </select>
          </template>
          <label>SponsorBlock</label>
          <label class="check" :title="t('web.sponsorBlockHint')"><input type="checkbox" v-model="sponsorBlock" :disabled="!hasFfmpeg" /> {{ t('web.sponsorBlock') }}</label>
        </div>
        <p v-if="partBad" class="warn small">{{ t('web.partBad') }}</p>
        <p v-else-if="tools && !hasFfmpeg" class="muted small">{{ t('web.optionsNeedFfmpeg') }}</p>
        <p v-else class="muted small">{{ t('web.optionsHint') }}</p>
      </details>

      <p v-if="checking && !tools" class="muted small">{{ t('web.checking') }}</p>
      <div v-else-if="!tools?.ytdlp" class="note warn small">
        <p>{{ t('web.noYtdlpHint') }}</p>
        <pre class="mono">winget install yt-dlp.yt-dlp</pre>
        <p>{{ t('web.noYtdlpThen') }} <button class="link" @click="openSettings">{{ t('web.openSettings') }}</button></p>
      </div>
      <template v-else>
        <p v-if="!tools.ffmpeg" class="note small">{{ t('web.noFfmpeg') }} <span class="mono">winget install Gyan.FFmpeg</span></p>
        <p v-if="needsCookies" class="note small">
          {{ t('web.cookiesHint') }} <button class="link" @click="openSettings">{{ t('web.openSettings') }}</button>
        </p>
      </template>
      <p v-if="target && urls.length > 1" class="warn small">{{ t('web.oneOnly') }}</p>
      <p class="muted small">{{ t('web.rights') }}</p>
    </template>

    <template #actions>
      <button @click="emit('close')">{{ t('common.cancel') }}</button>
      <button class="primary" :disabled="!canImport" @click="apply">
        {{ target ? t('web.download') : t('web.import', { n: urls.length }) }}
      </button>
    </template>
  </Modal>
</template>

<style scoped>
textarea {
  width: 100%;
  box-sizing: border-box;
  resize: vertical;
  font-family: var(--mono, monospace);
  font-size: 12px;
  margin: 4px 0 10px;
}
.note {
  background: var(--bg-3);
  border: 1px solid var(--line);
  border-radius: 6px;
  padding: 6px 8px;
  margin: 6px 0;
}
.note p {
  margin: 2px 0;
}
.note pre {
  margin: 4px 0;
  user-select: all;
}
.warn {
  color: var(--warn, #e0a030);
}
.opts {
  margin: 8px 0;
}
.opts summary {
  cursor: pointer;
  font-size: 12px;
  color: var(--text-2);
  margin-bottom: 6px;
}
.opts .inline {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.opts .time {
  width: 80px;
}
.link {
  border: none;
  background: none;
  padding: 0;
  color: var(--accent);
  text-decoration: underline;
  cursor: pointer;
}
</style>
