import { browser } from '@wdio/globals';
import { withExecuteOptions } from '@wdio/tauri-service';
import { waitForRawWindow } from './e2e-startup';
import { invokeWindow } from './invoke';

export async function waitForWindows(...expected: string[]) {
  let actual: string[] = [];
  try {
    await browser.waitUntil(async () => {
      actual = await browser.getWindowHandles();
      return actual.length === expected.length && expected.every((label) => actual.includes(label));
    });
  } catch (error) {
    throw new Error(`Expected native windows ${JSON.stringify(expected)}, found ${JSON.stringify(actual)}`, {
      cause: error,
    });
  }
}

export async function switchToTestWindow(label: string) {
  await browser.switchToWindow(label);
  await focusTestWindow(label);
}

async function focusTestWindow(label: string) {
  if (process.platform !== 'darwin') return;
  // Selecting the WebDriver context leaves the native window order unchanged.
  await invokeWindow(label, 'plugin:window|set_focus', { label });
  const target = withExecuteOptions({ windowLabel: label });
  await browser.waitUntil(() => browser.tauri.execute(() => !document.hidden, target), {
    timeoutMsg: `Native window ${label} did not become visible`,
  });
}

export async function switchToReadyWindow(main: string, label: string) {
  await waitForWindows(main, label);
  await switchToTestWindow(label);
  await waitForRawWindow(label);
}

export async function requestTestWindowClose(main: string, label: string) {
  if ((await browser.getWindowHandle()) !== main) await switchToTestWindow(main);
  await invokeWindow(main, 'plugin:window|close', { label });
  await waitForWindows(main);
}

export async function disposeTestWindow(main: string, label: string) {
  if ((await browser.getWindowHandles()).includes(label)) {
    // Release the owned fixture even when attachment or the native close request failed.
    await browser.switchToWindow(label);
    await browser.closeWindow();
    await waitForWindows(main);
  }
  if ((await browser.getWindowHandle()) !== main) {
    await browser.switchToWindow(main);
    await focusTestWindow(main).catch(() => {});
  }
}
