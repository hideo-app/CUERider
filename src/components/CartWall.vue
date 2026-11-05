<script setup lang="ts">
import { computed, ref } from 'vue'
import { useShowStore, CUE_COLORS } from '../stores/show'
import { useTransportStore } from '../stores/transport'
import type { CartSlot } from '../types'
import { formatTime } from '../utils/format'
import { pickMediaFiles } from '../platform'
import { t } from '../i18n'
import HotkeyInput from './HotkeyInput.vue'
import TimeInput from './TimeInput.vue'

const show = useShowStore()
const transport = useTransportStore()
const editMode = ref(false)
const editing = ref<CartSlot | null>(null)

const slots = computed(() => show.show.cart)

function runOf(slot: CartSlot) {
  return transport.runningByRef.get(slot.id)
}

async function onClick(slot: CartSlot) {
  if (editMode.value || !slot.file) {
    if (!slot.file && !editMode.value) {
      const [f] = await pickMediaFiles('audio', false)
      if (f) await show.setCartFile(slot, f)
      return
    }
    editing.value = slot
    return
  }
  transport.fireCart(slot)
}

async function chooseFile(slot: CartSlot) {
  const [f] = await pickMediaFiles('audio', false)
  if (f) await show.setCartFile(slot, f)
}

function clearSlot(slot: CartSlot) {
  transport.stopRef(slot.id)
  Object.assign(slot, { label: '', file: '', fileName: '', fileDuration: 0, color: '', loop: false })
  editing.value = null
}

function addSlots() {
  const n = show.show.settings.cartColumns
  for (let i = 0; i < n; i++)
    show.show.cart.push({ id: crypto.randomUUID(), label: '', color: '', file: '', fileName: '', volume: 0, fadeIn: 0, fadeOut: 0.2, loop: false, fileDuration: 0, hotkey: '', mode: 'toggle' })
}
</script>

<template>
  <section class="panel cart">
    <div class="panel-head">
      <span>{{ t('cart.title') }}</span>
      <div class="spacer"></div>
      <button class="icon" :class="{ on: editMode }" @click="editMode = !editMode" :title="t('cart.editTitle')">✎ {{ t('cart.edit') }}</button>
      <button class="icon" v-if="editMode" @click="addSlots" :title="t('cart.addRowTitle')">+ {{ t('cart.addRow') }}</button>
    </div>
    <div class="grid" :style="{ gridTemplateColumns: `repeat(${show.show.settings.cartColumns}, 1fr)` }">
      <button
        v-for="s in slots"
        :key="s.id"
        class="slot"
        :class="{ empty: !s.file, playing: !!runOf(s), edit: editMode }"
        :style="{ '--c': s.color || '#3a3f4b', '--p': runOf(s)?.duration ? (runOf(s)!.elapsed / runOf(s)!.duration) : 0 }"
        @click="onClick(s)"
        @contextmenu.prevent="editing = s"
      >
        <span class="fill"></span>
        <span class="label">{{ s.label || (s.file ? s.fileName : '+') }}</span>
        <span class="meta">
          <kbd v-if="s.hotkey">{{ s.hotkey }}</kbd>
          <span class="mono" v-if="runOf(s)">-{{ formatTime(Math.max(0, runOf(s)!.duration - runOf(s)!.elapsed), false) }}</span>
          <span class="mono" v-else-if="s.fileDuration">{{ formatTime(s.fileDuration, false) }}</span>
          <span v-if="s.loop">⟲</span>
        </span>
      </button>
    </div>

    <div v-if="editing" class="modal-bg" @mousedown.self="editing = null">
      <div class="modal">
        <h3>{{ t('cart.slot') }}</h3>
        <div class="form">
          <label>{{ t('cart.label') }}</label>
          <input v-model="editing.label" />
          <label>File</label>
          <div class="row">
            <span class="file" :title="editing.file">{{ editing.fileName || t('common.none') }}</span>
            <button @click="chooseFile(editing)">{{ t('common.choose') }}</button>
          </div>
          <label>{{ t('insp.color') }}</label>
          <div class="row">
            <button
              v-for="col in CUE_COLORS"
              :key="col"
              class="swatch"
              :class="{ on: editing.color === col }"
              :style="{ background: col || 'var(--bg)' }"
              @click="editing.color = col"
            ></button>
          </div>
          <label>{{ t('cart.key') }}</label>
          <HotkeyInput v-model="editing.hotkey" />
          <label>{{ t('cart.mode') }}</label>
          <select v-model="editing.mode">
            <option value="toggle">{{ t('cart.modeToggle') }}</option>
            <option value="restart">{{ t('cart.modeRestart') }}</option>
            <option value="overlap">{{ t('cart.modeOverlap') }}</option>
          </select>
          <label>{{ t('insp.volume') }}</label>
          <div class="row">
            <input type="range" min="-40" max="12" step="0.5" v-model.number="editing.volume" />
            <span class="mono">{{ editing.volume.toFixed(1) }} dB</span>
          </div>
          <label>Fade in</label>
          <TimeInput v-model="editing.fadeIn" />
          <label>{{ t('cart.fadeOutStop') }}</label>
          <TimeInput v-model="editing.fadeOut" />
          <label></label>
          <label class="check"><input type="checkbox" v-model="editing.loop" /> Loop</label>
        </div>
        <div class="actions">
          <button class="danger" @click="clearSlot(editing)">{{ t('cart.clear') }}</button>
          <div class="spacer"></div>
          <button class="primary" @click="editing = null">{{ t('common.done') }}</button>
        </div>
      </div>
    </div>
  </section>
</template>

<style scoped>
.cart {
  width: 520px;
  flex-shrink: 0;
}
.panel-head button.on {
  background: var(--accent);
  border-color: var(--accent);
}
.grid {
  display: grid;
  gap: 6px;
  padding: 8px;
  overflow: auto;
}
.slot {
  position: relative;
  overflow: hidden;
  height: 58px;
  flex-direction: column;
  align-items: flex-start;
  justify-content: space-between;
  padding: 6px 8px;
  background: color-mix(in srgb, var(--c) 35%, var(--bg-3));
  border: 1px solid color-mix(in srgb, var(--c) 70%, var(--line));
  text-align: left;
}
.slot:hover {
  filter: brightness(1.15);
}
.slot.empty {
  background: var(--bg);
  border-style: dashed;
  color: var(--text-3);
  align-items: center;
  justify-content: center;
}
.slot.playing {
  border-color: #7dffb0;
  box-shadow: 0 0 0 1px #7dffb0 inset;
}
.slot.edit {
  outline: 1px dashed var(--accent);
}
.fill {
  position: absolute;
  inset: 0;
  width: calc(var(--p) * 100%);
  background: rgba(255, 255, 255, 0.14);
  pointer-events: none;
}
.label {
  position: relative;
  font-weight: 600;
  width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.meta {
  position: relative;
  display: flex;
  gap: 6px;
  align-items: center;
  font-size: 11px;
  color: var(--text-2);
}
.slot.empty .meta {
  display: none;
}

.modal-bg {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.55);
  display: grid;
  place-items: center;
  z-index: 50;
}
.modal {
  width: 440px;
  background: var(--bg-2);
  border: 1px solid var(--line);
  border-radius: 10px;
  padding: 16px;
}
.modal h3 {
  margin: 0 0 12px;
  font-size: 15px;
}
.form {
  display: grid;
  grid-template-columns: 110px 1fr;
  gap: 8px 10px;
  align-items: center;
}
.form > label:not(.check) {
  color: var(--text-2);
  font-size: 12px;
}
.row {
  display: flex;
  gap: 6px;
  align-items: center;
  flex-wrap: wrap;
}
.row input[type='range'] {
  flex: 1;
}
.file {
  flex: 1;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.check {
  display: flex;
  gap: 6px;
  align-items: center;
}
.swatch {
  width: 20px;
  height: 20px;
  padding: 0;
}
.swatch.on {
  outline: 2px solid #fff;
  outline-offset: 1px;
}
.actions {
  display: flex;
  margin-top: 16px;
  gap: 8px;
}
.spacer {
  flex: 1;
}
</style>
