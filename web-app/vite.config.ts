import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

// The app is served by the Rust server under /app/ (assets) and every page
// route returns web/app/index.html. `pnpm dev` proxies the API and the
// WebSocket to a running bmo-ai (BMO_DEV_SERVER, default localhost:8080).
const target = process.env.BMO_DEV_SERVER ?? 'http://localhost:8080';

export default defineConfig({
  base: '/app/',
  plugins: [svelte()],
  build: {
    outDir: '../web/app',
    emptyOutDir: true,
    target: 'es2022',
    // hls.js alone is ~580 KB; it only loads on the video pages.
    chunkSizeWarningLimit: 700,
  },
  server: {
    proxy: {
      '/api': target,
      '/ws': { target, ws: true },
      '/fonts': target,
      '/theme.css': target,
      '/theme.js': target,
      '/bmo-face.wasm': target,
    },
  },
});
