import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';

export default defineConfig({
  plugins: [react()],
  // Keep Rust compiler output visible when running through `tauri dev`.
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: { ignored: ['**/src-tauri/**', '**/workspace/**'] },
  },
  envPrefix: ['VITE_', 'TAURI_ENV_'],
});
