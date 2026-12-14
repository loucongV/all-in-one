import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { defineConfig, type Plugin } from 'vite'
import react from '@vitejs/plugin-react'

function aioBootstrapPlugin(): Plugin {
  return {
    name: 'aio-bootstrap-endpoint',
    configureServer(server) {
      server.middlewares.use('/__aio_bootstrap', (_req, res) => {
        const endpointFile = path.join(os.homedir(), '.aio', 'desktop-endpoint.json')
        try {
          const raw = fs.readFileSync(endpointFile, 'utf8')
          res.setHeader('Content-Type', 'application/json')
          res.end(raw)
        } catch {
          res.statusCode = 404
          res.setHeader('Content-Type', 'application/json')
          res.end(JSON.stringify({ error: 'desktop-endpoint.json not found' }))
        }
      })
    },
  }
}

export default defineConfig({
  base: './',
  publicDir: '../assets',
  plugins: [react(), aioBootstrapPlugin()],
  build: {
    rollupOptions: {
      output: {
        manualChunks(id) {
          if (!id.includes('node_modules')) return
          if (id.includes('@xterm')) return 'vendor-xterm'
          if (
            id.includes('highlight.js') ||
            id.includes('lowlight') ||
            id.includes('react-markdown') ||
            id.includes('remark-') ||
            id.includes('rehype-') ||
            id.includes('unified') ||
            id.includes('mdast-') ||
            id.includes('hast-') ||
            id.includes('micromark')
          ) {
            return 'vendor-markdown'
          }
          if (id.includes('lucide-react')) return 'vendor-icons'
          if (id.includes('react-dom') || id.includes('/react/') || id.includes('zustand')) {
            return 'vendor-react'
          }
        },
      },
    },
  },
  server: {
    host: '127.0.0.1',
    port: 5173,
  },
})
