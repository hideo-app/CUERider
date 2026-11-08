<script setup lang="ts">
// Settings → Files and media: the show's files, backups, media from links.
import { useShowStore } from '../../stores/show'
import { openBackupFolder } from '../../platform'
import { t } from '../../i18n'
import WebMediaSettings from '../WebMediaSettings.vue'

const emit = defineEmits<{ open: [dialog: 'relink' | 'collect'] }>()
const show = useShowStore()

async function openBackups() {
  try {
    await openBackupFolder()
  } catch (e) {
    show.lastError = String(e)
  }
}
</script>

<template>
  <div class="sec">
    <section class="group">
      <h4 class="group-head">{{ t('settings.grp.showFiles') }}</h4>
      <div class="srow">
        <span class="srow-label">{{ t('settings.showFiles') }}</span>
        <div class="srow-control">
          <button @click="emit('open', 'relink')" :disabled="!show.missingFiles.size">{{ t('relink.open') }}</button>
          <button @click="emit('open', 'collect')">{{ t('collect.open') }}</button>
        </div>
        <p class="srow-hint">{{ t('settings.showFilesHint') }}</p>
      </div>
      <div class="srow">
        <span class="srow-label">{{ t('settings.backups') }}</span>
        <div class="srow-control">
          <button @click="openBackups">{{ t('settings.openBackups') }}</button>
        </div>
        <p class="srow-hint">{{ t('settings.backupsHint') }}</p>
      </div>
    </section>
    <!-- checks the tools, the cache and the sign-ins: mounted with this section -->
    <WebMediaSettings />
  </div>
</template>
