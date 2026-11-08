import vue from '@vitejs/plugin-vue'
import { defineConfig } from 'vite'
import { resolve } from 'node:path'
import { readFileSync } from 'node:fs'

/** the program's version (src/version.ts) */
const version = JSON.parse(readFileSync(resolve(import.meta.dirname, 'package.json'), 'utf8')).version as string

// https://vite.dev/config/  — configured for Tauri
export default defineConfig({
  plugins: [vue()],
  define: { __APP_VERSION__: JSON.stringify(version) },
  clearScreen: false,
  // one address, the one the app loads (src-tauri/tauri.conf.json devUrl): on "localhost" Vite
  // may listen on IPv6 only, and the app's WebView2, trying IPv4 first, then waited ~20 s
  server: {
    host: '127.0.0.1',
    port: 5175,
    strictPort: true,
    // Rust and build output is not the frontend: src-tauri/target alone holds tens of
    // thousands of files, which a fresh Vite went through before its first answer (the app
    // window waited ~20 s on every `tauri dev`)
    watch: { ignored: ['**/src-tauri/**', '**/fx-host/**', '**/obs-plugin/**', '**/daw-plugin/**', '**/dist/**', '**/screenshots-remote/**'] },
  },
  envPrefix: ['VITE_', 'TAURI_'],
  build: {
    target: 'es2022',
    rollupOptions: {
      input: {
        main: resolve(import.meta.dirname, 'index.html'),
        output: resolve(import.meta.dirname, 'output.html'),
        // the remote control page, served to phones by src-tauri/src/remote.rs
        remote: resolve(import.meta.dirname, 'remote.html'),
      },
    },
  },
})
