import { createApp } from 'vue'
import { createPinia } from 'pinia'
import './style.css'
import App from './App.vue'
import { ensurePlatformReady } from './platform'
import { loadKeyboardLayout } from './utils/keyLabels'

// key labels as printed on this keyboard (shortcuts match the physical keys)
void loadKeyboardLayout()

ensurePlatformReady().then(() => {
  createApp(App).use(createPinia()).mount('#app')
})
