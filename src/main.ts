import { createApp } from 'vue'
import { createPinia } from 'pinia'
import './style.css'
import App from './App.vue'
import { ensurePlatformReady } from './platform'
import { loadKeyboardLayout } from './utils/keyLabels'
import { blockNativeContextMenu } from './utils/contextMenu'

// key labels as printed on this keyboard (shortcuts match the physical keys)
void loadKeyboardLayout()
// right-click: the app's own menus (the browser's only in text fields)
blockNativeContextMenu()

ensurePlatformReady().then(() => {
  createApp(App).use(createPinia()).mount('#app')
})
