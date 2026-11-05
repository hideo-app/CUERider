import { createApp } from 'vue'
import { createPinia } from 'pinia'
import './style.css'
import App from './App.vue'
import { ensurePlatformReady } from './platform'

ensurePlatformReady().then(() => {
  createApp(App).use(createPinia()).mount('#app')
})
