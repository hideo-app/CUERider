<script setup lang="ts">
// Leaving Show mode on a workspace with a passcode: it is asked first.
import { onMounted, ref } from 'vue'
import { useShowStore } from '../../stores/show'
import { t } from '../../i18n'
import Modal from './Modal.vue'

const emit = defineEmits<{ close: [] }>()
const show = useShowStore()
const code = ref('')
const wrong = ref(false)
const field = ref<HTMLInputElement | null>(null)

onMounted(() => field.value?.focus())

async function submit() {
  if (await show.unlock(code.value)) emit('close')
  else {
    wrong.value = true
    code.value = ''
    field.value?.focus()
  }
}
</script>

<template>
  <Modal :title="t('passcode.title')" @close="emit('close')">
    <form class="insp-grid" @submit.prevent="submit">
      <label for="ws-passcode">{{ t('passcode.label') }}</label>
      <input id="ws-passcode" ref="field" v-model="code" type="password" autocomplete="off" @input="wrong = false" />
      <label></label>
      <span v-if="wrong" class="warn small" role="alert">{{ t('passcode.wrong') }}</span>
      <span v-else class="muted small">{{ t('passcode.hint') }}</span>
    </form>
    <template #actions>
      <button @click="emit('close')">{{ t('common.cancel') }}</button>
      <button class="primary" :disabled="!code" @click="submit">{{ t('passcode.unlock') }}</button>
    </template>
  </Modal>
</template>
