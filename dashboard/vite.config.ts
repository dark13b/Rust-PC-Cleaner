import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'

export default defineConfig(async ({ mode }) => {
  const plugins = [react()]
  if (mode !== 'test') {
    const { default: tailwindcss } = await import('@tailwindcss/vite')
    plugins.push(tailwindcss())
  }
  return {
    plugins,
    // Some Windows sandboxes deny realpath on ancestor directories.
    resolve: { preserveSymlinks: process.env.ATLAS_PRESERVE_SYMLINKS === '1' },
    build: {
      rollupOptions: {
        output: {
          manualChunks(id) {
            if (id.includes('node_modules/recharts') || id.includes('node_modules\\recharts')) {
              return 'vendor-recharts';
            }
            if (id.includes('node_modules/framer-motion') || id.includes('node_modules\\framer-motion')) {
              return 'vendor-motion';
            }
            if (id.includes('node_modules/lucide-react') || id.includes('node_modules\\lucide-react')) {
              return 'vendor-icons';
            }
            if (
              id.includes('node_modules/react/') ||
              id.includes('node_modules\\react\\') ||
              id.includes('node_modules/react-dom/') ||
              id.includes('node_modules\\react-dom\\')
            ) {
              return 'vendor-react';
            }
          },
        },
      },
    },
    server: {
      host: '127.0.0.1',
      port: 5173,
      proxy: {
        '/api': 'http://127.0.0.1:8742',
      },
    },
    test: {
      exclude: ['node_modules', 'dist', 'e2e/**'],
    },
  }
})
