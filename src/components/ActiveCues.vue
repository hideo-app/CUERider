<script setup lang="ts">
import { instanceProgress, useTransportStore, type RunningCue } from '../stores/transport'
import { Infinity as InfinityIcon, LayoutGrid, Pause, Play, Repeat, SkipBack, Square, TrendingDown } from 'lucide-vue-next'
import { formatTime } from '../utils/format'
import { t } from '../i18n'
import { useShowStore } from '../stores/show'

const transport = useTransportStore()
const show = useShowStore()

function remaining(r: RunningCue) {
  if (r.state === 'prewait') return r.prewaitDuration - r.prewaitElapsed
  return r.duration ? r.duration - r.elapsed : 0
}
function scrub(e: MouseEvent, r: RunningCue) {
  const el = e.currentTarget as HTMLElement
  const rect = el.getBoundingClientRect()
  transport.seekInstance(r.iid, ((e.clientX - rect.left) / rect.width) * r.duration)
}
function warn(r: RunningCue) {
  return r.state === 'running' && !r.loop && r.duration > 0 && remaining(r) < 10
}
</script>

<template>
  <section class="panel active">
    <div class="panel-head">
      <span>{{ t('active.title') }}</span>
      <span class="muted">{{ transport.running.length }}</span>
      <div class="spacer"></div>
      <button class="icon" :disabled="!transport.running.length" @click="transport.panic()">{{ t('top.stopAll') }}</button>
    </div>
    <div class="list">
      <div v-if="!transport.running.length" class="empty muted">{{ t('active.empty') }}</div>
      <div
        v-for="r in transport.running"
        :key="r.iid"
        class="item"
        :class="[r.state, { warn: warn(r), child: !!r.parentIid }]"
        :style="{ '--p': instanceProgress(r), '--c': r.color || 'var(--accent)' }"
      >
        <div class="bar"></div>
        <div
          v-if="r.seekable && r.duration > 0 && r.state !== 'prewait'"
          class="scrub"
          :title="t('active.scrubTitle')"
          @mousedown="scrub($event, r)"
        ></div>
        <div class="row">
          <span class="num mono"><LayoutGrid v-if="r.fromCart" :size="13" /><template v-else>{{ r.number }}</template></span>
          <span class="name">{{ r.name }}</span>
          <span class="state" v-if="r.state === 'prewait'">{{ t('active.prewait') }}</span>
          <span class="state" v-else-if="r.state === 'paused'">{{ t('active.paused') }}</span>
          <span class="state" v-else-if="r.state === 'stopping'">{{ t('active.stopping') }}</span>
          <span v-if="r.loop" class="state"><Repeat :size="13" /></span>
          <span class="time mono">
            {{ formatTime(r.state === 'prewait' ? r.prewaitElapsed : r.elapsed) }}
          </span>
          <span class="rem mono">
            <template v-if="r.duration || r.state === 'prewait'">-{{ formatTime(Math.max(0, remaining(r))) }}</template>
            <InfinityIcon v-else-if="r.type !== 'group'" :size="14" />
          </span>
          <template v-if="r.seekable && r.state !== 'prewait'">
            <button class="icon" @click="transport.seekInstance(r.iid, 0)" :title="t('active.restart')"><SkipBack :size="14" /></button>
            <button class="icon" @click="transport.nudgeInstance(r.iid, -10)" :title="t('active.back10')">-10</button>
            <button class="icon" @click="transport.nudgeInstance(r.iid, 10)" :title="t('active.fwd10')">+10</button>
          </template>
          <button class="icon" @click="transport.togglePauseInstance(r.iid)" :title="r.state === 'paused' ? t('top.resume') : t('top.pause')"><component :is="r.state === 'paused' ? Play : Pause" :size="14" fill="currentColor" /></button>
          <button class="icon" @click="transport.stopInstance(r.iid, show.show.settings.panicFade)" :title="t('active.panic')"><TrendingDown :size="14" /></button>
          <button class="icon" @click="transport.stopInstance(r.iid, 0)" :title="t('active.stopNow')"><Square :size="13" fill="currentColor" /></button>
        </div>
      </div>
    </div>
  </section>
</template>

<style scoped>
.active {
  flex: 1;
  min-width: 0;
}
.list {
  overflow: auto;
  padding: 6px;
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.empty {
  padding: 20px;
  text-align: center;
}
.item {
  position: relative;
  border-radius: 6px;
  background: var(--bg-3);
  overflow: hidden;
  border-left: 4px solid var(--c);
}
.bar {
  position: absolute;
  inset: 0;
  width: calc(var(--p) * 100%);
  background: rgba(46, 204, 113, 0.2);
  pointer-events: none;
}
.scrub {
  position: absolute;
  left: 0;
  right: 0;
  bottom: 0;
  height: 7px;
  cursor: pointer;
  z-index: 1;
  background: linear-gradient(90deg, var(--c) calc(var(--p) * 100%), rgba(255, 255, 255, 0.06) calc(var(--p) * 100%));
  opacity: 0.7;
}
.scrub:hover {
  height: 10px;
  opacity: 1;
}
.item.child {
  margin-left: 16px;
  opacity: 0.85;
}
.item.prewait .bar {
  background: rgba(255, 197, 61, 0.2);
}
.item.paused .bar {
  background: rgba(255, 197, 61, 0.12);
}
.item.warn {
  animation: blink 1s steps(2) infinite;
}
.item.warn .bar {
  background: rgba(229, 72, 77, 0.3);
}
@keyframes blink {
  50% {
    background: #3a1d20;
  }
}
.row {
  position: relative;
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 4px 6px 9px 8px;
}
.num {
  width: 34px;
  font-weight: 600;
}
.name {
  flex: 1;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  font-weight: 500;
}
.state {
  font-size: 11px;
  color: var(--warn);
}
.time {
  color: var(--text-2);
  width: 64px;
  text-align: right;
}
.rem {
  font-size: 16px;
  font-weight: 700;
  width: 84px;
  text-align: right;
}
.row button {
  padding: 2px 7px;
  font-size: 11px;
}
</style>
