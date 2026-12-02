import { $, browser } from '@wdio/globals';
import { withExecuteOptions } from '@wdio/tauri-service';

export const waitForMainWindow = () => waitForRawWindow('main');

export async function reloadRawWindow(label: string) {
  const target = withExecuteOptions({ windowLabel: label });
  // The refresh command can return while WKWebView still serves the old document.
  await browser.tauri.execute(() => {
    document.documentElement.setAttribute('data-e2e-reloading', '');
  }, target);
  try {
    await browser.refresh();
    await waitForRawWindow(label);
  } catch (error) {
    await browser.tauri
      .execute(() => {
        document.documentElement.removeAttribute('data-e2e-reloading');
      }, target)
      .catch(() => {});
    throw error;
  }
}

export async function waitForRawWindow(label: string) {
  try {
    await $('//html[not(@data-e2e-reloading)]//button[normalize-space()="Settings"]').waitForDisplayed();
  } catch (error) {
    const state = await browser
      .execute(() => {
        const root = document.getElementById('root');
        const sidebar = root?.querySelector('aside');
        return {
          url: `${location.origin}${location.pathname}`,
          readyState: document.readyState,
          hidden: document.hidden,
          language: document.documentElement.lang,
          rootMounted: Boolean(root?.firstElementChild),
          sidebar: sidebar ? sidebar.getClientRects().length > 0 : null,
          sidebarButtons: Array.from(sidebar?.querySelectorAll('button') ?? [])
            .slice(0, 12)
            .map((button) => button.getAttribute('aria-label') || button.textContent?.trim()),
          alert: root?.querySelector('[role="alert"]')?.textContent?.slice(0, 500),
          startupError: document.documentElement.dataset.e2eStartupError,
        };
      })
      .catch((probeError: unknown) => ({ probeError: String(probeError) }));
    throw new Error(`RAW window ${label} did not become ready: ${JSON.stringify(state)}`, { cause: error });
  }
}
