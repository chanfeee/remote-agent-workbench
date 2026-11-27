import { fileURLToPath } from 'node:url';
import { playwright } from '@vitest/browser-playwright';
import { defineConfig } from 'vitest/config';
import frontendConfig from './vite.config.ts';

const artifacts = new URL('../../.artifacts/test/desktop-browser/', import.meta.url);
const attachmentsDir = fileURLToPath(new URL('reports/attachments', artifacts));
const browserTests = ['tests/browser/**/*.browser.tsx'];

export default defineConfig({
  plugins: frontendConfig({ command: 'serve', mode: 'test' }).plugins,
  envDir: false,
  cacheDir: fileURLToPath(new URL('vite', artifacts)),
  optimizeDeps: { entries: browserTests, include: ['@radix-ui/react-menu'] },
  server: {
    host: '127.0.0.1',
    fs: { allow: [fileURLToPath(new URL('.', import.meta.url)), attachmentsDir] },
  },
  test: {
    include: browserTests,
    reporters: ['default', 'junit'],
    outputFile: { junit: fileURLToPath(new URL('reports/junit.xml', artifacts)) },
    attachmentsDir,
    browser: {
      enabled: true,
      headless: true,
      provider: playwright(),
      instances: [{ browser: 'chromium' }],
    },
  },
});
