import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import tailwindcss from '@tailwindcss/vite'
import { fileURLToPath } from 'node:url'

export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: { alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) } },
  server: { port: 5178, strictPort: true, fs: { allow: ['..'] } },
  // 两个页面：设置窗口和录音胶囊（Tauri 的两个窗口）。
  build: { rollupOptions: { input: { main: 'index.html', capsule: 'capsule.html' } } },
  clearScreen: false,
})
