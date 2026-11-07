/**
 * The remote control page: a phone or a tablet on the local network, served by CueRider
 * itself (src-tauri/src/remote.rs). See src/engine/remoteControl.ts for the app's side.
 */
import { createApp } from 'vue'
import RemoteApp from './RemoteApp.vue'
import './remote.css'

createApp(RemoteApp).mount('#app')
