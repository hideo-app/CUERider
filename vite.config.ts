import vue from '@vitejs/plugin-vue'
import { defineConfig } from 'vite'
import { resolve } from 'node:path'

// https://vite.dev/config/  — configured for Tauri
export default defineConfig({
  plugins: [vue()],
  clearScreen: false,
  server: { port: 5175, strictPort: true },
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
