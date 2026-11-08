<script setup lang="ts">
import { useShowStore } from '../../stores/show'
import { useTransportStore } from '../../stores/transport'
import { computed } from 'vue'
import type { TextCue, TextPosition } from '../../types'
import { t, type MessageKey } from '../../i18n'
const show = useShowStore()
const transport = useTransportStore()
import TimeInput from '../TimeInput.vue'
import GeometryEditor from './GeometryEditor.vue'

const props = defineProps<{ cue: TextCue }>()
const FONTS = ['Inter, Segoe UI, sans-serif', 'Georgia, serif', 'Arial Black, sans-serif', 'Consolas, monospace', 'Impact, sans-serif']
const POSITIONS: TextPosition[] = ['lowerThird', 'center', 'top', 'bottom']

const hasBox = computed({
  get: () => !!props.cue.style.background,
  set: (v: boolean) => (props.cue.style.background = v ? 'rgba(0,0,0,0.6)' : ''),
})

/** preview box: same layout as the output, scaled to the inspector width */
const previewStyle = computed(() => {
  const st = props.cue.style
  // output: size px at 1080p height → preview height is 9/16 of its width
  return {
    fontFamily: st.font,
    fontSize: `calc(${st.size} * 100cqw * 9 / 16 / 1080)`,
    fontWeight: st.bold ? 700 : 400,
    fontStyle: st.italic ? 'italic' : 'normal',
    color: st.color,
    background: st.background || 'transparent',
    padding: st.background ? '0.3em 0.6em' : '0',
    opacity: props.cue.opacity,
  }
})
</script>

<template>
  <div class="insp">
    <textarea v-model="cue.text" rows="3" :placeholder="t('text.placeholder')"></textarea>
    <div class="preview">
      <div class="layer" :class="'pos-' + cue.style.position" :style="{ textAlign: cue.style.align, '--dx': cue.style.offsetX + '%', '--dy': cue.style.offsetY + '%' }">
        <span class="inner" :style="previewStyle">{{ cue.text || t('text.placeholder') }}</span>
      </div>
    </div>
    <div class="insp-grid">
      <label>{{ t('text.font') }}</label>
      <select v-model="cue.style.font">
        <option v-for="f in FONTS" :key="f" :value="f">{{ f.split(',')[0] }}</option>
      </select>
      <label>{{ t('text.size') }}</label>
      <div class="inline">
        <input type="number" min="8" max="400" v-model.number="cue.style.size" style="width: 70px" />
        <label class="check"><input type="checkbox" v-model="cue.style.bold" /> <b>B</b></label>
        <label class="check"><input type="checkbox" v-model="cue.style.italic" /> <i>I</i></label>
      </div>
      <label>{{ t('text.color') }}</label>
      <div class="inline">
        <input type="color" v-model="cue.style.color" />
        <label class="check"><input type="checkbox" v-model="hasBox" /> {{ t('text.box') }}</label>
        <input v-if="hasBox" class="mono" v-model="cue.style.background" style="width: 150px" />
      </div>
      <label>{{ t('text.position') }}</label>
      <select v-model="cue.style.position">
        <option v-for="p in POSITIONS" :key="p" :value="p">{{ t(`text.pos.${p}` as MessageKey) }}</option>
      </select>
      <label>{{ t('text.align') }}</label>
      <select v-model="cue.style.align">
        <option value="left">{{ t('text.alignLeft') }}</option>
        <option value="center">{{ t('text.alignCenter') }}</option>
        <option value="right">{{ t('text.alignRight') }}</option>
      </select>
      <label>{{ t('text.offset') }}</label>
      <div class="inline">
        X <input type="number" min="-100" max="100" v-model.number="cue.style.offsetX" style="width: 64px" />
        Y <input type="number" min="-100" max="100" v-model.number="cue.style.offsetY" style="width: 64px" />
        <span class="muted small">%</span>
      </div>
      <label>{{ t('insp.duration') }}</label>
      <div class="inline">
        <TimeInput v-model="cue.duration" />
        <span class="muted small">{{ t('text.durationHint') }}</span>
      </div>
      <label>Fade in</label>
      <TimeInput v-model="cue.fadeIn" />
      <label>Fade out</label>
      <TimeInput v-model="cue.fadeOut" />
      <label>{{ t('insp.opacity') }}</label>
      <div class="slider">
        <input type="range" min="0" max="1" step="0.01" v-model.number="cue.opacity" />
        <span class="val">{{ Math.round(cue.opacity * 100) }}%</span>
      </div>
      <label>{{ t('insp.target') }}</label>
      <select v-model="cue.target">
        <option value="auto">{{ show.autoTargetLabel(show.listOfCue(cue.id)) }}</option>
        <option v-for="o in show.videoOutputs" :key="o.id" :value="o.id">{{ o.label }}</option>
      </select>
      <label>{{ t('geo.title') }}</label>
      <GeometryEditor :target="cue" crop @change="transport.cueGeometryChanged(cue)" />
    </div>
  </div>
</template>

<style scoped>
.preview {
  position: relative;
  width: 100%;
  aspect-ratio: 16 / 9;
  background: repeating-conic-gradient(#1d2026 0% 25%, #15171b 0% 50%) 0 0 / 16px 16px;
  border: 1px solid var(--line);
  border-radius: 6px;
  overflow: hidden;
  container-type: inline-size;
}
.layer {
  position: absolute;
  max-width: 90%;
  transform: translate(var(--dx), var(--dy));
}
.inner {
  display: inline-block;
  white-space: pre-wrap;
  line-height: 1.2;
  border-radius: 0.15em;
}
.pos-lowerThird {
  left: 5%;
  bottom: 10%;
}
.pos-center {
  left: 50%;
  top: 50%;
  transform: translate(calc(-50% + var(--dx)), calc(-50% + var(--dy)));
}
.pos-top {
  left: 50%;
  top: 6%;
  transform: translate(calc(-50% + var(--dx)), var(--dy));
}
.pos-bottom {
  left: 50%;
  bottom: 6%;
  transform: translate(calc(-50% + var(--dx)), var(--dy));
}
</style>
