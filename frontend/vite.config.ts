/// <reference types="vitest" />
import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import { readFileSync, statSync, readdirSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { join } from 'node:path'

const pkg = JSON.parse(readFileSync(new URL('./package.json', import.meta.url), 'utf8')) as { version: string }

// YYYYMMDDTHHMMSS in UTC — the same shape as the backend's build time.
function stamp(d: Date): string {
  return d.toISOString().replace(/[-:]/g, '').replace(/\.\d{3}Z$/, '')
}

// The newest source file is when this frontend was last "built": in a
// production build that is now; under the dev server it is the last edit,
// so a hot update shows up as a new version in the UI.
function latestSourceMtime(dir: string): Date {
  let latest = new Date(0)
  const walk = (d: string) => {
    for (const name of readdirSync(d)) {
      const p = join(d, name)
      const st = statSync(p)
      if (st.isDirectory()) {
        if (name !== '__tests__') walk(p)
      } else if (st.mtime > latest) {
        latest = st.mtime
      }
    }
  }
  try {
    walk(dir)
  } catch {
    /* no source dir: keep the epoch */
  }
  return latest
}

// virtual:build-info → { version, buildTime }. Under the dev server the
// module is invalidated whenever a source file changes, so the next render
// reads the new build time.
function buildInfoPlugin() {
  const id = 'virtual:build-info'
  const resolved = '\0' + id
  const srcDir = fileURLToPath(new URL('./src', import.meta.url))
  const load = () =>
    `export default ${JSON.stringify({
      version: pkg.version,
      buildTime: stamp(latestSourceMtime(srcDir)),
    })}`
  return {
    name: 'thunderhead-build-info',
    resolveId(source: string) {
      if (source === id) return resolved
      return null
    },
    load(moduleId: string) {
      if (moduleId === resolved) return load()
      return null
    },
    handleHotUpdate(ctx) {
      if (!ctx.file.startsWith(srcDir)) return
      const mod = ctx.server.moduleGraph.getModuleById(resolved)
      if (mod) ctx.server.moduleGraph.invalidateModule(mod)
    },
  }
}

// https://vite.dev/config/
export default defineConfig(({ command }) => ({
  plugins: [react(), buildInfoPlugin()],
  server: {
    port: 3000,
    open: true
  },
  build: {
    outDir: 'build'
  },
  test: {
    environment: 'jsdom',
    forceExit: true,
    testTimeout: 5000
  },
  define: {
    'process.env': {}
  }
}))
