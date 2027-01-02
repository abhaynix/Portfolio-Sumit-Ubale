import type {} from 'vite-react-ssg/node'

import react from '@vitejs/plugin-react'
import { defineConfig } from 'vite'

// https://vite.dev/config/
export default defineConfig({
  // The year the HTML was prerendered, so hydration can match it.
  define: { __BUILD_YEAR__: new Date().getFullYear() },
  plugins: [react()],
  // The admin panel calls the Rust server (`cd server && cargo run`).
  server: { proxy: { '/api': 'http://127.0.0.1:8080' } },
  ssgOptions: {
    // /gallery -> dist/gallery/index.html, so the server answers the extensionless
    // URLs the redirects point at without any rewrite rules.
    dirStyle: 'nested',
    script: 'defer',
    // beasties (critical-CSS inlining) is not installed; without this it warns
    // on every build.
    beastiesOptions: false,
  },
})
