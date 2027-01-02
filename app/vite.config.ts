import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import tailwindcss from '@tailwindcss/vite'
import { fileURLToPath } from 'node:url'

export default defineConfig(({ mode }) => ({
  plugins: [react(), tailwindcss()],
  publicDir: mode === 'phone' ? false : 'public',
  resolve: {
    alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) },
    dedupe: ['react', 'react-dom', '@alightjs/core'],
  },
  server: { port: 5178, strictPort: true, fs: { allow: ['..', '../../Alight'] } },
  // 两个页面：设置窗口和录音胶囊（Tauri 的两个窗口）。
  // `--mode phone` 只打录音纪要那一页，放进手机包。
  build: mode === 'phone'
    ? { outDir: '../android/app/src/main/assets/minutes', emptyOutDir: true, rollupOptions: { input: 'phone.html' } }
    : { rollupOptions: { input: { main: 'index.html', capsule: 'capsule.html' } } },
  clearScreen: false,
}))
