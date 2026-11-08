<script setup lang="ts">
/**
 * Bus preview: a floating panel (not modal: the show goes on with it open) with every audio
 * bus's meter and a thumbnail of every video output. The native video buses draw their
 * thumbnails only while this panel asks for them (src-tauri/src/video: video_thumbnail).
 */
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { MonitorSpeaker, X } from 'lucide-vue-next'
import { useShowStore } from '../stores/show'
import { isTauri, tauriInvoke } from '../platform'
import { videoBridge } from '../engine/videoBridge'
import { busEnabled } from '../types'
import LevelMeter from './LevelMeter.vue'
import { t } from '../i18n'

const emit = defineEmits<{ close: [] }>()
const show = useShowStore()

const audio = computed(() => show.visibleBuses.map((id) => ({ id, name: show.busName(id), on: busEnabled(show.show.settings, id) })))
const video = computed(() => show.videoOutputs.map((o) => ({ ...o, native: isTauri && videoBridge().isNative(o.id) })))

// ---------- thumbnails: asked for 5 times a second while open ----------
const canvases = new Map<string, HTMLCanvasElement>()
const has = ref<Record<string, boolean>>({})
function setCanvas(id: string, el: unknown) {
  if (el instanceof HTMLCanvasElement) canvases.set(id, el)
  else canvases.delete(id)
}
let timer: ReturnType<typeof setInterval> | null = null
let busy = false
async function poll() {
  if (busy) return
  busy = true
  try {
    for (const o of video.value) {
      if (!o.native || !o.on) continue
      const buf = await tauriInvoke<ArrayBuffer>('video_thumbnail', { target: o.id }).catch(() => null)
      const c = canvases.get(o.id)
      if (!buf || buf.byteLength < 8 || !c) continue
      const head = new DataView(buf, 0, 8)
      const w = head.getUint32(0, true)
      const h = head.getUint32(4, true)
      if (!w || !h || buf.byteLength < 8 + w * h * 4) continue
      if (c.width !== w) c.width = w
      if (c.height !== h) c.height = h
      c.getContext('2d')?.putImageData(new ImageData(new Uint8ClampedArray(buf, 8, w * h * 4), w, h), 0, 0)
      if (!has.value[o.id]) has.value = { ...has.value, [o.id]: true }
    }
  } finally {
    busy = false
  }
}
onMounted(() => {
  if (!isTauri) return
  void poll()
  timer = setInterval(() => void poll(), 200)
})
onBeforeUnmount(() => {
  if (timer) clearInterval(timer)
})

// ---------- moved by its header, as the Performance panel ----------
const pos = ref({ right: 470, bottom: 52 })
let drag: { x: number; y: number; right: number; bottom: number } | null = null
function startDrag(e: MouseEvent) {
  if ((e.target as HTMLElement).closest('button')) return
  drag = { x: e.clientX, y: e.clientY, ...pos.value }
  window.addEventListener('mousemove', moveDrag)
  window.addEventListener('mouseup', endDrag)
}
function moveDrag(e: MouseEvent) {
  if (!drag) return
  pos.value = {
    right: Math.max(0, Math.min(window.innerWidth - 120, drag.right - (e.clientX - drag.x))),
    bottom: Math.max(0, Math.min(window.innerHeight - 60, drag.bottom - (e.clientY - drag.y))),
  }
}
function endDrag() {
  drag = null
  window.removeEventListener('mousemove', moveDrag)
  window.removeEventListener('mouseup', endDrag)
}
onBeforeUnmount(endDrag)
</script>

<template>
  <section class="buspv" role="dialog" :aria-label="t('buspv.title')" :style="{ right: pos.right + 'px', bottom: pos.bottom + 'px' }">
    <header @mousedown="startDrag">
      <MonitorSpeaker :size="15" />
      <strong>{{ t('buspv.title') }}</strong>
      <button class="icon" :title="t('common.close')" :aria-label="t('common.close')" @click="emit('close')"><X :size="15" /></button>
    </header>
    <div class="body">
      <h4>{{ t('buspv.audio') }}</h4>
      <div class="meters">
        <template v-for="b in audio" :key="b.id">
          <span class="name" :class="{ off: !b.on }" :title="b.name">{{ b.name }}</span>
          <LevelMeter v-if="b.on" :bus="b.id" />
          <span v-else class="muted small">{{ t('buspv.off') }}</span>
        </template>
      </div>

      <h4>{{ t('buspv.video') }}</h4>
      <div class="thumbs">
        <figure v-for="o in video" :key="o.id">
          <div class="screen">
            <canvas v-if="o.native && o.on" :ref="(el) => setCanvas(o.id, el)" :aria-label="o.name"></canvas>
            <span v-if="!o.on" class="note muted small">{{ t('buspv.off') }}</span>
            <span v-else-if="!o.native" class="note muted small">{{ t('buspv.noThumb') }}</span>
            <span v-else-if="!has[o.id]" class="note muted small">…</span>
          </div>
          <figcaption :title="o.name">{{ o.name }}</figcaption>
        </figure>
      </div>
      <p v-if="!isTauri" class="muted small">{{ t('buspv.browser') }}</p>
    </div>
  </section>
</template>

<style scoped>
.buspv {
  position: fixed;
  z-index: 70;
  width: 460px;
  max-height: calc(100vh - 80px);
  display: flex;
  flex-direction: column;
  background: var(--bg-3);
  border: 1px solid var(--line);
  border-radius: 8px;
  box-shadow: 0 10px 30px rgba(0, 0, 0, 0.5);
  font-size: 12px;
}
header {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 8px 6px 12px;
  border-bottom: 1px solid var(--line);
  cursor: move;
  user-select: none;
}
header strong {
  font-size: 12px;
}
header .icon {
  margin-left: auto;
  padding: 3px;
}
.body {
  overflow-y: auto;
  overscroll-behavior: contain;
  padding: 4px 12px 12px;
}
h4 {
  margin: 12px 0 6px;
  font-size: 10px;
  text-transform: uppercase;
  letter-spacing: 0.06em;
  color: var(--text-3);
}
.meters {
  display: grid;
  grid-template-columns: minmax(80px, 140px) minmax(0, 1fr);
  gap: 6px 10px;
  align-items: center;
}
.meters :deep(canvas) {
  width: 100%;
}
.name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.name.off {
  color: var(--text-3);
}
.thumbs {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(130px, 1fr));
  gap: 10px;
}
figure {
  margin: 0;
  min-width: 0;
}
.screen {
  position: relative;
  aspect-ratio: 16 / 9;
  background: #000;
  border: 1px solid var(--line);
  border-radius: 4px;
  overflow: hidden;
  display: grid;
  place-items: center;
}
.screen canvas {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  object-fit: contain;
}
.note {
  position: relative;
  text-align: center;
  padding: 0 6px;
}
figcaption {
  margin-top: 4px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--text-2);
}
</style>
