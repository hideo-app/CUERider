<script setup lang="ts">
import type { Cue, SecondTrigger } from '../../types'
import { Piano } from 'lucide-vue-next'
import { describeNet, learnedTrigger, netState } from '../../engine/netTrigger'
import { t, type MessageKey } from '../../i18n'
import HotkeyInput from '../HotkeyInput.vue'
import { midiState, learnMidi, applyLearned, cancelLearn, describeMidi } from '../../engine/midi'
import { nextFire } from '../../engine/wallClock'
import { timecodeState } from '../../engine/timecodeIn'
import { formatTc, parseTc } from '../../engine/timecode'
import { useShowStore } from '../../stores/show'
import { intlLocale } from '../../i18n'
import { computed } from 'vue'

const props = defineProps<{ cue: Cue }>()
const show = useShowStore()

// ---------- timecode trigger: written at the workspace rate ----------
const tcFps = computed(() => show.show.settings.timecode.fps)
const tcValid = computed(() => parseTc(props.cue.triggers.timecode.time, tcFps.value) !== null)
function commitTc(e: Event) {
  const tc = parseTc((e.target as HTMLInputElement).value, tcFps.value)
  if (tc) props.cue.triggers.timecode.time = formatTc(tc, tcFps.value).replace(';', ':')
}
/** "Learn": the timecode being heard now */
function learnTc() {
  if (timecodeState.text) props.cue.triggers.timecode.time = timecodeState.text.replace(';', ':')
}

/** "Learn": the last message that came in */
function learnNet() {
  if (netState.last) Object.assign(props.cue.triggers.network, learnedTrigger(netState.last))
}

async function learn() {
  if (midiState.learning) return cancelLearn()
  const m = await learnMidi()
  applyLearned(props.cue.triggers.midi, m)
}

const next = computed(() => {
  const d = nextFire(props.cue)
  return d ? d.toLocaleString(intlLocale.value, { weekday: 'short', hour: '2-digit', minute: '2-digit', second: '2-digit' }) : ''
})

const SECOND: SecondTrigger[] = ['nothing', 'panic', 'stop', 'hardStop', 'hardStopRestart', 'devamp', 'newInstance']
const DAYS = [1, 2, 3, 4, 5, 6, 0]

function toggleDay(days: number[], d: number) {
  const i = days.indexOf(d)
  if (i >= 0) days.splice(i, 1)
  else days.push(d)
}
</script>

<template>
  <div class="insp">
    <div class="insp-grid">
      <label>{{ t('insp.hotkey') }}</label>
      <HotkeyInput v-model="cue.triggers.hotkey" />
      <label></label>
      <label class="check"><input type="checkbox" v-model="cue.triggers.onRelease" /> {{ t('trig.onRelease') }}</label>
      <label>{{ t('trig.second') }}</label>
      <select v-model="cue.triggers.secondTrigger">
        <option v-for="s in SECOND" :key="s" :value="s">{{ t(`trig.second.${s}` as MessageKey) }}</option>
      </select>
    </div>
    <p class="muted small">{{ t('trig.secondHint') }}</p>

    <h4>MIDI</h4>
    <div class="insp-grid">
      <label></label>
      <label class="check"><input type="checkbox" v-model="cue.triggers.midi.enabled" /> {{ t('trig.midiEnable') }}</label>
      <label></label>
      <div class="inline">
        <button :class="{ learning: midiState.learning }" @click="learn" :disabled="!midiState.supported">
          <Piano v-if="!midiState.learning" :size="14" /> {{ midiState.learning ? t('trig.midiListening') : t('trig.midiLearn') }}
        </button>
        <span v-if="cue.triggers.midi.enabled" class="muted small mono">{{ describeMidi(cue.triggers.midi) }}</span>
      </div>
      <template v-if="cue.triggers.midi.enabled">
        <label>{{ t('trig.midiMessage') }}</label>
        <select v-model="cue.triggers.midi.kind">
          <option value="noteOn">Note On</option>
          <option value="noteOff">Note Off</option>
          <option value="cc">Control Change</option>
          <option value="pc">Program Change</option>
        </select>
        <label>{{ t('trig.midiChannel') }}</label>
        <select v-model.number="cue.triggers.midi.channel">
          <option :value="0">{{ t('trig.any') }}</option>
          <option v-for="ch in 16" :key="ch" :value="ch">{{ ch }}</option>
        </select>
        <label>{{ cue.triggers.midi.kind === 'cc' ? t('trig.midiController') : cue.triggers.midi.kind === 'pc' ? t('trig.midiProgram') : t('trig.midiNote') }}</label>
        <div class="inline">
          <input type="number" min="-1" max="127" v-model.number="cue.triggers.midi.data1" style="width: 80px" />
          <span class="muted small">-1 = {{ t('trig.any') }}</span>
        </div>
        <template v-if="cue.triggers.midi.kind !== 'pc'">
          <label>{{ cue.triggers.midi.kind === 'cc' ? t('trig.midiValue') : t('trig.midiVelocity') }}</label>
          <div class="inline">
            <select v-model="cue.triggers.midi.data2Op" style="width: 90px">
              <option value="any">{{ t('trig.any') }}</option>
              <option value="eq">=</option>
              <option value="gt">&gt;</option>
              <option value="lt">&lt;</option>
            </select>
            <input v-if="cue.triggers.midi.data2Op !== 'any'" type="number" min="0" max="127" v-model.number="cue.triggers.midi.data2" style="width: 80px" />
          </div>
        </template>
      </template>
    </div>

    <h4>{{ t('trig.wallClock') }}</h4>
    <div class="insp-grid">
      <label></label>
      <label class="check"><input type="checkbox" v-model="cue.triggers.wallClock.enabled" /> {{ t('trig.wallClockEnable') }}</label>
      <template v-if="cue.triggers.wallClock.enabled">
        <label>{{ t('trig.time') }}</label>
        <input type="time" step="1" v-model="cue.triggers.wallClock.time" style="width: 130px" />
        <label>{{ t('trig.days') }}</label>
        <div class="days">
          <button
            v-for="d in DAYS"
            :key="d"
            class="day"
            :class="{ on: cue.triggers.wallClock.days.includes(d) }"
            :aria-pressed="cue.triggers.wallClock.days.includes(d)"
            @click="toggleDay(cue.triggers.wallClock.days, d)"
          >
            {{ t(`day.${d}` as MessageKey) }}
          </button>
        </div>
        <label></label>
        <span class="muted small">{{ cue.triggers.wallClock.days.length ? '' : t('trig.everyDay') }}</span>
        <label>{{ t('trig.nextFire') }}</label>
        <span class="mono small">{{ next || '—' }}</span>
      </template>
    </div>

    <h4>{{ t('trig.timecode') }}</h4>
    <div class="insp-grid">
      <label></label>
      <label class="check"><input type="checkbox" v-model="cue.triggers.timecode.enabled" /> {{ t('trig.timecodeEnable') }}</label>
      <template v-if="cue.triggers.timecode.enabled">
        <label>{{ t('trig.time') }}</label>
        <div class="inline">
          <input class="mono" :class="{ bad: !tcValid }" style="width: 120px" :value="cue.triggers.timecode.time" placeholder="01:00:00:00" spellcheck="false" @change="commitTc" />
          <button :disabled="!timecodeState.text" :title="t('trig.timecodeLearnHint')" @click="learnTc">{{ t('trig.learn') }}</button>
          <span v-if="timecodeState.text" class="mono small muted">{{ timecodeState.text }}</span>
        </div>
        <label></label>
        <span v-if="!show.show.settings.timecode.enabled" class="warn small">{{ t('trig.timecodeOff') }}</span>
        <span v-else class="muted small">{{ t('trig.timecodeHint') }}</span>
      </template>
    </div>

    <h4>{{ t('trig.network') }}</h4>
    <div class="insp-grid">
      <label></label>
      <label class="check"><input type="checkbox" v-model="cue.triggers.network.enabled" /> {{ t('trig.networkEnable') }}</label>
      <template v-if="cue.triggers.network.enabled">
        <label>{{ t('trig.networkKind') }}</label>
        <div class="inline">
          <select v-model="cue.triggers.network.kind" style="width: 130px">
            <option value="osc">OSC</option>
            <option value="udp">{{ t('trig.networkUdp') }}</option>
          </select>
          <button :disabled="!netState.last" :title="netState.last ? describeNet(netState.last) : t('trig.networkLearnNone')" @click="learnNet">{{ t('trig.learn') }}</button>
        </div>
        <label>{{ cue.triggers.network.kind === 'osc' ? t('trig.networkAddress') : t('trig.networkText') }}</label>
        <input class="mono" v-model.trim="cue.triggers.network.address" :placeholder="cue.triggers.network.kind === 'osc' ? '/cuerider/jingle' : 'JINGLE'" spellcheck="false" />
        <template v-if="cue.triggers.network.kind === 'osc'">
          <label>{{ t('trig.networkArgs') }}</label>
          <input class="mono" v-model="cue.triggers.network.args" :placeholder="t('trig.any')" spellcheck="false" />
        </template>
        <label></label>
        <span v-if="!show.show.settings.osc.enabled" class="warn small">{{ t('trig.networkOff') }}</span>
        <span v-else class="muted small">{{ t('trig.networkHint', { port: show.show.settings.osc.port }) }}</span>
      </template>
    </div>

    <h4>{{ t('trig.duck') }}</h4>

    <div class="insp-grid">
      <label></label>
      <label class="check"><input type="checkbox" v-model="cue.triggers.duck.enabled" /> {{ t('trig.duckEnable') }}</label>
      <template v-if="cue.triggers.duck.enabled">
        <label>{{ t('trig.duckAmount') }}</label>
        <div class="slider">
          <input type="range" min="1" max="40" step="1" v-model.number="cue.triggers.duck.amount" />
          <span class="val">-{{ cue.triggers.duck.amount }} dB</span>
        </div>
        <label>{{ t('trig.duckFade') }}</label>
        <input type="number" min="0" max="10" step="0.1" v-model.number="cue.triggers.duck.fadeTime" style="width: 80px" />
      </template>
    </div>
  </div>
</template>

<style scoped>
.days {
  display: flex;
  gap: 3px;
  flex-wrap: wrap;
}
.day {
  padding: 2px 7px;
  font-size: 11px;
}
.learning {
  background: #4a3a10;
  border-color: var(--warn);
}
.day.on {
  background: var(--accent-strong);
  border-color: var(--accent-strong);
  color: #fff;
}
</style>
