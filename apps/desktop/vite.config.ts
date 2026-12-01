import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import { createReadStream, readdirSync, readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

// Both development and packaged previews use the same locally bundled PDF resources.
const pdfRoot = fileURLToPath(new URL('./node_modules/pdfjs-dist/', import.meta.url));
const pdfAssets = ['cmaps', 'standard_fonts', 'wasm'].flatMap((directory) =>
  readdirSync(`${pdfRoot}${directory}`, { withFileTypes: true })
    .filter((entry) => entry.isFile())
    .map((entry) => `${directory}/${entry.name}`),
);
export default defineConfig(({ mode }) => ({
  plugins: [
    react(),
    ...(mode === 'e2e'
      ? [
          {
            name: 'desktop-e2e-entry',
            transformIndexHtml: {
              order: 'pre' as const,
              handler: (html: string) => html.replace('src="/src/main.tsx"', 'src="/tests/e2e-entry.ts"'),
            },
          },
        ]
      : []),
    {
      name: 'pdf-resources',
      generateBundle() {
        for (const name of pdfAssets)
          this.emitFile({ type: 'asset', fileName: `pdf-assets/${name}`, source: readFileSync(`${pdfRoot}${name}`) });
      },
      configureServer(server) {
        server.middlewares.use('/pdf-assets/', (request, response, next) => {
          const name = request.url?.slice(1);
          if (!name || !pdfAssets.includes(name)) return next();
          response.setHeader('Content-Type', name.endsWith('.wasm') ? 'application/wasm' : 'application/octet-stream');
          createReadStream(`${pdfRoot}${name}`).pipe(response);
        });
      },
    },
  ],
  clearScreen: false,
  server: { port: 1420, strictPort: true },
  ...(mode === 'development' && { envDir: process.env.REMOTE_CODEX_DEV_ENV_DIR }),
  ...(mode === 'test' && { cacheDir: '../../.artifacts/test/desktop-unit/vite' }),
  build: {
    target: 'safari15',
    chunkSizeWarningLimit: 1000,
    rollupOptions: {
      output: {
        codeSplitting: {
          groups: [
            {
              name: 'shared-runtime',
              // Reserve shared runtime helpers before feature groups collect their dependencies.
              // Otherwise the entry's imports of these helpers also load Monaco and PDF.js.
              test: /(?:[\\/]node_modules[\\/]react[\\/]|@oxc-project[+/]runtime(?:@|[\\/])|vite[\\/]preload-helper)/,
              priority: 1,
            },
            {
              name: 'monaco',
              test: /\/node_modules\/(?:monaco-editor|@monaco-editor)\//,
              // Monaco has circular internals that break when Rolldown splits them across chunks.
            },
            { name: 'xterm', test: /\/node_modules\/@xterm\// },
            { name: 'markdown', test: /\/node_modules\/(?:react-markdown|remark-[^/]+|rehype-[^/]+|katex)\// },
            { name: 'pdf', test: /\/node_modules\/pdfjs-dist\// },
          ],
        },
      },
    },
    outDir: mode === 'e2e' ? '../../.artifacts/test/desktop-e2e/frontend' : '../../target/desktop-frontend',
    emptyOutDir: true,
  },
}));
