<script setup lang="ts">
// Settings → General: playback, cue templates, the workspace passcode.
import { computed, ref } from 'vue'
import { useShowStore, cueTypeLabel } from '../../stores/show'
import { TRANSITION_MODES, type CueType } from '../../types'
import { transitionLabel } from '../../stores/transport'
import { t } from '../../i18n'
import TimeInput from '../TimeInput.vue'

const show = useShowStore()
// followed: the show can be replaced while the settings are open (open, undo)
const s = computed(() => show.show.settings)

// ---------- workspace passcode ----------
const newPasscode = ref('')
async function applyPasscode(code: string) {
  await show.setPasscode(code)
  newPasscode.value = ''
}
</script>

<template>
  <div class="sec">
    <section class="group">
      <h4 class="group-head">{{ t('settings.grp.playback') }}</h4>
      <div class="srow">
        <span class="srow-label">{{ t('insp.transition') }}</span>
        <div class="srow-control">
          <select v-model="s.transition">
            <option v-for="k in TRANSITION_MODES" :key="k" :value="k">{{ transitionLabel(k) }}</option>
          </select>
          <template v-if="s.transition === 'crossfade' || s.transition === 'fadeout'">
            <span class="sublabel">{{ t('settings.duration') }}</span>
            <TimeInput v-model="s.transitionTime" />
          </template>
        </div>
        <p class="srow-hint">{{ t('settings.transitionHint') }}</p>
      </div>
      <div class="srow">
        <span class="srow-label">{{ t('settings.goLock') }}</span>
        <div class="srow-control">
          <input class="num-input" type="number" min="0" max="2000" step="50" v-model.number="s.goLockMs" :aria-label="t('settings.goLock')" />
          <span class="unit">ms</span>
        </div>
        <p class="srow-hint">{{ t('settings.goLockHint') }}</p>
      </div>
      <label class="srow">
        <span class="srow-label">{{ t('settings.doubleClick') }}</span>
        <span class="srow-control"><input type="checkbox" v-model="s.goOnDoubleClick" /> <span>{{ t('settings.goOnDoubleClick') }}</span></span>
        <span class="srow-hint">{{ t('settings.goOnDoubleClickHint') }}</span>
      </label>
      <div class="srow">
        <span class="srow-label">{{ t('settings.panicFade') }}</span>
        <div class="srow-control"><TimeInput v-model="s.panicFade" /></div>
        <p class="srow-hint">{{ t('settings.panicHint') }}</p>
      </div>
      <label class="srow">
        <span class="srow-label">{{ t('settings.afterPlay') }}</span>
        <span class="srow-control"><input type="checkbox" v-model="s.autoRemovePlayed" /> <span>{{ t('settings.autoRemove') }}</span></span>
      </label>
    </section>

    <section v-if="Object.keys(s.templates ?? {}).length" class="group">
      <h4 class="group-head">{{ t('tpl.title') }}</h4>
      <p class="group-hint">{{ t('tpl.hint') }}</p>
      <div v-for="type in Object.keys(s.templates ?? {}) as CueType[]" :key="type" class="srow">
        <span class="srow-label">{{ cueTypeLabel(type) }}</span>
        <div class="srow-control">
          <button :disabled="!show.canEdit" @click="show.clearTemplate(type)">{{ t('tpl.remove') }}</button>
        </div>
      </div>
    </section>

    <!-- last: it locks this very dialog -->
    <section class="group">
      <h4 class="group-head">{{ t('settings.grp.protection') }}</h4>
      <div class="srow">
        <span class="srow-label">{{ t('passcode.setting') }}</span>
        <div class="srow-control">
          <input v-model="newPasscode" type="password" autocomplete="new-password" :placeholder="show.hasPasscode ? t('passcode.change') : t('passcode.new')" :disabled="!show.canEdit" />
          <button :disabled="!show.canEdit || !newPasscode" @click="applyPasscode(newPasscode)">{{ t('passcode.set') }}</button>
          <button v-if="show.hasPasscode" :disabled="!show.canEdit" @click="applyPasscode('')">{{ t('passcode.remove') }}</button>
        </div>
        <p class="srow-hint">{{ show.hasPasscode ? t('passcode.on') : t('passcode.settingHint') }}</p>
      </div>
    </section>
  </div>
</template>
