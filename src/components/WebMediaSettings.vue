<script setup lang="ts">
// Settings → Files → Media from the web: yt-dlp / ffmpeg, sign-in cookies, video quality,
// the download cache and its expiry. Kept on this computer (see engine/webMedia).
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { Check } from 'lucide-vue-next'
import { useShowStore } from '../stores/show'
import { confirmDialog, openFolder, pickFile, pickFolder } from '../platform'
import { cacheDir, cacheInfo, checkTools, cleanCache, clearLogin, formatBytes, LOGIN_SITES, openLogin, refreshLogin, VIDEO_HEIGHTS, webMedia, type CacheInfo } from '../engine/webMedia'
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

// ---------- signed in inside CueRider: checked on opening, and when the app comes back to the
// front (the sign-in window was just closed) ----------
const checkLogin = () => {
  if (c.cookies === 'app') void refreshLogin()
}
onMounted(() => {
  checkLogin()
  window.addEventListener('focus', checkLogin)
})
onBeforeUnmount(() => window.removeEventListener('focus', checkLogin))
watch(() => c.cookies, checkLogin)
const isSignedIn = (key: string) => !!webMedia.signedIn?.includes(key)
const loginState = computed(() => {
  const on = LOGIN_SITES.filter((s) => isSignedIn(s.key)).map((s) => s.name)
  if (webMedia.signedIn === null) return t('web.loginChecking')
  return on.length ? t('web.loginSignedIn', { sites: on.join(', ') }) : t('web.loginNone')
})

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
async function signOut() {
  if (!(await confirmDialog(t('web.loginClearConfirm')))) return
  try {
    await clearLogin()
    show.lastInfo = t('web.loginCleared')
  } catch (e) {
    show.lastError = String((e as Error)?.message ?? e)
  }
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
  <!-- one group of the Files section: rows and tags come from SettingsDialog's layout primitives -->
  <section class="group" data-anchor="web">
    <h4 class="group-head">{{ t('web.settingsTitle') }} <span class="pc-tag">{{ t('settings.thisComputer') }}</span></h4>
    <p class="group-hint">{{ t('web.settingsHint') }}</p>
    <div class="srow">
      <span class="srow-label">{{ t('web.quality') }}</span>
      <div class="srow-control">
        <select v-model.number="c.maxHeight" :aria-label="t('web.quality')">
          <option v-for="h in VIDEO_HEIGHTS" :key="h" :value="h">{{ h ? `${h}p` : t('web.qualityBest') }}</option>
        </select>
      </div>
    </div>
    <div class="srow">
      <span class="srow-label">{{ t('web.cache') }}</span>
      <div class="srow-control">
        <span class="path" :title="cacheDir()">{{ cacheDir() }}</span>
        <button @click="chooseDir">{{ t('common.choose') }}</button>
        <button v-if="c.dir" @click="resetDir">{{ t('web.auto') }}</button>
        <button @click="openFolder(cacheDir())" :disabled="!info?.files">{{ t('collect.openFolder') }}</button>
      </div>
    </div>
    <div class="srow">
      <span class="srow-label">{{ t('web.cacheUsed') }}</span>
      <div class="srow-control">
        <span class="small">{{ info ? t('web.cacheSize', { n: info.files, size: formatBytes(info.bytes) }) : '…' }}</span>
        <span v-if="info?.pinned" class="small warn" :title="t('web.ephemeralHint')">· {{ t('web.cachePinned', { n: info.pinned }) }}</span>
        <button @click="cleanNow(false)" :disabled="busy || !info?.files">{{ t('web.cleanNow') }}</button>
        <button @click="cleanNow(true)" :disabled="busy || !info?.files">{{ t('web.clear') }}</button>
      </div>
    </div>
    <div class="srow">
      <span class="srow-label">{{ t('web.expiry') }}</span>
      <div class="srow-control">
        <input class="num-input" type="number" min="0" max="3650" v-model.number="c.days" :aria-label="t('web.expiry')" />
        <span class="unit">{{ t('web.days') }}</span>
      </div>
      <p class="srow-hint">{{ t('web.expiryHint') }}</p>
    </div>

    <h5 class="group-sub">{{ t('settings.grp.advanced') }}</h5>
    <div class="srow">
      <span class="srow-label">yt-dlp</span>
      <div class="srow-control">
        <span class="path" :class="{ warn: !webMedia.tools?.ytdlp }" :title="webMedia.tools?.ytdlp">
          {{ webMedia.tools?.ytdlp ? `${webMedia.tools.ytdlpVersion || '?'} · ${webMedia.tools.ytdlp}` : t('web.notFound') }}
        </span>
        <button @click="chooseTool('ytdlp')">{{ t('common.choose') }}</button>
        <button v-if="c.ytdlp" @click="resetTool('ytdlp')" :title="t('web.autoFind')">{{ t('web.auto') }}</button>
      </div>
    </div>
    <div class="srow">
      <span class="srow-label">ffmpeg</span>
      <div class="srow-control">
        <span class="path" :class="{ muted: !webMedia.tools?.ffmpeg }" :title="webMedia.tools?.ffmpeg">{{ webMedia.tools?.ffmpeg || t('web.ffmpegMissing') }}</span>
        <button @click="chooseTool('ffmpeg')">{{ t('common.choose') }}</button>
        <button v-if="c.ffmpeg" @click="resetTool('ffmpeg')" :title="t('web.autoFind')">{{ t('web.auto') }}</button>
      </div>
      <p class="srow-hint">{{ t('web.install') }} <span class="mono">winget install yt-dlp.yt-dlp Gyan.FFmpeg</span></p>
    </div>
    <div class="srow">
      <span class="srow-label">{{ t('web.cookies') }}</span>
      <div class="srow-control">
        <select v-model="c.cookies" :aria-label="t('web.cookies')">
          <option value="app">{{ t('web.cookiesApp') }}</option>
          <option value="file">{{ t('web.cookiesFile') }}</option>
        </select>
        <template v-if="c.cookies === 'file'">
          <span class="path" :class="{ muted: !c.cookieFile }" :title="c.cookieFile">{{ c.cookieFile || t('web.noCookieFile') }}</span>
          <button @click="chooseCookieFile">{{ t('common.choose') }}</button>
        </template>
      </div>
    </div>
    <div v-if="c.cookies === 'app'" class="srow">
      <span class="srow-label">{{ t('web.login') }}</span>
      <div class="srow-control">
        <button
          v-for="s in LOGIN_SITES"
          :key="s.key"
          :class="{ 'signed-in': isSignedIn(s.key) }"
          :title="isSignedIn(s.key) ? t('web.loginSiteOn', { site: s.name }) : t('web.loginSiteOff', { site: s.name })"
          @click="openLogin(s.url)"
        >
          <Check v-if="isSignedIn(s.key)" :size="13" aria-hidden="true" />{{ s.name }}
        </button>
        <button :disabled="!webMedia.signedIn?.length" @click="signOut">{{ t('web.loginClear') }}</button>
      </div>
      <p class="srow-hint" :class="{ ok: !!webMedia.signedIn?.length }" role="status">{{ loginState }}</p>
      <p class="srow-hint">{{ t('web.loginHint') }}</p>
    </div>
    <p class="srow-hint">{{ t('web.rights') }}</p>
    <details class="help">
      <summary>{{ t('settings.howItWorks') }}</summary>
      <p>{{ t('web.cookiesHintLong') }}</p>
    </details>
  </section>
</template>

<style scoped>
/* a site signed in to: green, with a tick */
button.signed-in {
  color: var(--go);
  border-color: color-mix(in srgb, var(--go) 50%, var(--line));
  gap: 4px;
}
.srow-hint.ok {
  color: var(--go);
}
.path {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 12px;
}
.small {
  font-size: 11px;
}
</style>
