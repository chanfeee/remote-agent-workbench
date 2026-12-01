import { $, browser } from '@wdio/globals';

export const waitForMainWindow = () => waitForRawWindow('main');

export async function waitForRawWindow(label: string) {
  try {
    await $('button=Settings').waitForDisplayed();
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
