<script setup lang="ts">
// Settings → Files → Media from the web: yt-dlp / ffmpeg, sign-in cookies, video quality,
// the download cache and its expiry. Kept on this computer (see engine/webMedia).
import { onMounted, ref } from 'vue'
import { useShowStore } from '../stores/show'
import { confirmDialog, openFolder, pickFile, pickFolder } from '../platform'
import { cacheDir, cacheInfo, checkTools, cleanCache, COOKIE_BROWSERS, formatBytes, VIDEO_HEIGHTS, webMedia, type CacheInfo } from '../engine/webMedia'
import { t } from '../i18n'

const show = useShowStore()
const c = webMedia.config
const info = ref<CacheInfo | null>(null)
const busy = ref(false)

async function refresh() {
  await checkTools()
  info.value = await cacheInfo()
}
onMounted(refresh)

const EXE = [{ name: 'Program', extensions: ['exe'] }]
async function chooseTool(which: 'ytdlp' | 'ffmpeg') {
  const p = await pickFile(EXE)
  if (!p) return
  c[which] = p
  await refresh()
}
async function resetTool(which: 'ytdlp' | 'ffmpeg') {
  c[which] = ''
  await refresh()
}
async function chooseCookieFile() {
  const p = await pickFile([{ name: 'cookies.txt', extensions: ['txt'] }])
  if (p) c.cookieFile = p
}
async function chooseDir() {
  const d = await pickFolder()
  if (!d) return
  c.dir = d
  info.value = await cacheInfo()
}
async function resetDir() {
  c.dir = ''
  info.value = await cacheInfo()
}

async function cleanNow(all: boolean) {
  if (all && !(await confirmDialog(t(info.value?.pinned ? 'web.clearConfirmPinned' : 'web.clearConfirm', { n: info.value?.pinned ?? 0 })))) return
  busy.value = true
  const r = await cleanCache(show, all)
  busy.value = false
  if (r) {
    info.value = r
    show.lastInfo = t('web.cleaned', { n: r.removed, size: formatBytes(r.freed) })
  }
}
</script>

<template>
  <div class="web" data-anchor="web">
    <div class="col">
      <strong>{{ t('web.settingsTitle') }}</strong>
      <span class="muted small">{{ t('web.settingsHint') }}</span>
    </div>
    <div class="insp-grid">
      <label>yt-dlp</label>
      <div class="inline">
        <span class="path" :class="{ warn: !webMedia.tools?.ytdlp }" :title="webMedia.tools?.ytdlp">
          {{ webMedia.tools?.ytdlp ? `${webMedia.tools.ytdlpVersion || '?'} · ${webMedia.tools.ytdlp}` : t('web.notFound') }}
        </span>
        <button @click="chooseTool('ytdlp')">{{ t('common.choose') }}</button>
        <button v-if="c.ytdlp" @click="resetTool('ytdlp')" :title="t('web.autoFind')">{{ t('web.auto') }}</button>
      </div>
      <label>ffmpeg</label>
      <div class="inline">
        <span class="path" :class="{ muted: !webMedia.tools?.ffmpeg }" :title="webMedia.tools?.ffmpeg">{{ webMedia.tools?.ffmpeg || t('web.ffmpegMissing') }}</span>
        <button @click="chooseTool('ffmpeg')">{{ t('common.choose') }}</button>
        <button v-if="c.ffmpeg" @click="resetTool('ffmpeg')" :title="t('web.autoFind')">{{ t('web.auto') }}</button>
      </div>
      <label>Deno</label>
      <span class="path" :class="{ muted: !webMedia.tools?.deno }">{{ webMedia.tools?.deno || t('web.denoMissing') }}</span>
      <label></label>
      <span class="muted small">{{ t('web.install') }} <span class="mono">winget install yt-dlp.yt-dlp Gyan.FFmpeg DenoLand.Deno</span></span>

      <label>{{ t('web.cookies') }}</label>
      <div class="inline">
        <select v-model="c.cookies" :aria-label="t('web.cookies')">
          <option value="none">{{ t('web.cookiesNone') }}</option>
          <option value="browser">{{ t('web.cookiesBrowser') }}</option>
          <option value="file">{{ t('web.cookiesFile') }}</option>
        </select>
        <select v-if="c.cookies === 'browser'" v-model="c.browser" :aria-label="t('web.cookiesBrowser')">
          <option v-for="b in COOKIE_BROWSERS" :key="b" :value="b">{{ b[0].toUpperCase() + b.slice(1) }}</option>
        </select>
        <template v-if="c.cookies === 'file'">
          <span class="path" :class="{ muted: !c.cookieFile }" :title="c.cookieFile">{{ c.cookieFile || t('web.noCookieFile') }}</span>
          <button @click="chooseCookieFile">{{ t('common.choose') }}</button>
        </template>
      </div>
      <label></label>
      <span class="muted small">{{ c.cookies === 'browser' && c.browser !== 'firefox' ? t('web.cookiesChromeHint') : t('web.cookiesHintLong') }}</span>

      <label>{{ t('web.quality') }}</label>
      <select v-model.number="c.maxHeight" :aria-label="t('web.quality')" style="width: 140px">
        <option v-for="h in VIDEO_HEIGHTS" :key="h" :value="h">{{ h ? `${h}p` : t('web.qualityBest') }}</option>
      </select>

      <label>{{ t('web.cache') }}</label>
      <div class="inline">
        <span class="path" :title="cacheDir()">{{ cacheDir() }}</span>
        <button @click="chooseDir">{{ t('common.choose') }}</button>
        <button v-if="c.dir" @click="resetDir">{{ t('web.auto') }}</button>
        <button @click="openFolder(cacheDir())" :disabled="!info?.files">{{ t('collect.openFolder') }}</button>
      </div>
      <label></label>
      <div class="inline">
        <span class="small">{{ info ? t('web.cacheSize', { n: info.files, size: formatBytes(info.bytes) }) : '…' }}</span>
        <span v-if="info?.pinned" class="small warn" :title="t('web.ephemeralHint')">· {{ t('web.cachePinned', { n: info.pinned }) }}</span>
        <button @click="cleanNow(false)" :disabled="busy || !info?.files">{{ t('web.cleanNow') }}</button>
        <button @click="cleanNow(true)" :disabled="busy || !info?.files">{{ t('web.clear') }}</button>
      </div>
      <label>{{ t('web.expiry') }}</label>
      <div class="inline">
        <input type="number" min="0" max="3650" v-model.number="c.days" style="width: 70px" :aria-label="t('web.expiry')" />
        <span class="muted small">{{ t('web.expiryHint') }}</span>
      </div>
      <label></label>
      <label class="check"><input type="checkbox" v-model="c.autoRedownload" /> {{ t('web.autoRedownload') }}</label>
    </div>
    <p class="muted small">{{ t('web.rights') }}</p>
  </div>
</template>

<style scoped>
.web {
  border-top: 1px solid var(--line);
  margin-top: 10px;
  padding-top: 10px;
}
.col {
  display: flex;
  flex-direction: column;
  gap: 2px;
  margin-bottom: 8px;
}
.path {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 12px;
}
.warn {
  color: var(--warn);
}
</style>
