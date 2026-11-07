<script setup lang="ts">
// "From a link": cues from web pages (YouTube, Instagram, TikTok…), downloaded with yt-dlp
import { computed, onMounted, ref } from 'vue'
import { useShowStore } from '../../stores/show'
import { isTauri } from '../../platform'
import { checkTools, importUrls, parseUrls, siteOf, webMedia, type WebKind } from '../../engine/webMedia'
import { isMediaCue } from '../../types'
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

/** Instagram and TikTok often want a signed-in account */
const needsCookies = computed(() => webMedia.config.cookies === 'none' && (sites.value.has('instagram') || sites.value.has('tiktok')))
const canImport = computed(() => isTauri && !!tools.value?.ytdlp && urls.value.length > 0 && (!target.value || urls.value.length === 1))

function apply() {
  if (!canImport.value) return
  if (!target.value) webMedia.config.lastKind = kind.value
  importUrls(show, target.value ? urls.value.slice(0, 1) : urls.value, kind.value, target.value?.id, webMedia.dialog?.cart)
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

      <p v-if="checking && !tools" class="muted small">{{ t('web.checking') }}</p>
      <div v-else-if="!tools?.ytdlp" class="note warn small">
        <p>{{ t('web.noYtdlpHint') }}</p>
        <pre class="mono">winget install yt-dlp.yt-dlp</pre>
        <p>{{ t('web.noYtdlpThen') }} <button class="link" @click="openSettings">{{ t('web.openSettings') }}</button></p>
      </div>
      <template v-else>
        <p v-if="!tools.ffmpeg" class="note small">{{ t('web.noFfmpeg') }} <span class="mono">winget install Gyan.FFmpeg</span></p>
        <p v-if="sites.has('youtube') && !tools.deno" class="note small">{{ t('web.noDeno') }} <span class="mono">winget install DenoLand.Deno</span></p>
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
.link {
  border: none;
  background: none;
  padding: 0;
  color: var(--accent);
  text-decoration: underline;
  cursor: pointer;
}
</style>
