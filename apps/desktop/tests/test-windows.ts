import { browser } from '@wdio/globals';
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

export async function switchToReadyWindow(main: string, label: string) {
  await waitForWindows(main, label);
  await browser.switchToWindow(label);
  await waitForRawWindow(label);
}

export async function requestTestWindowClose(main: string, label: string) {
  await invokeWindow(main, 'plugin:window|close', { label });
  await waitForWindows(main);
  await browser.switchToWindow(main);
}

export async function disposeTestWindow(main: string, label: string) {
  if ((await browser.getWindowHandles()).includes(label)) {
    // Release the owned fixture even when attachment or the native close request failed.
    await browser.switchToWindow(label);
    await browser.closeWindow();
    await waitForWindows(main);
  }
  await browser.switchToWindow(main);
}
