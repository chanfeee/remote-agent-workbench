import { $, browser, expect } from '@wdio/globals';
import { withExecuteOptions } from '@wdio/tauri-service';
import { closeContentTestWindow } from './content-windows';
import { invokeWindow } from './invoke';

const setFullscreen = (label: string, value: boolean) =>
  invokeWindow(label, 'plugin:window|set_fullscreen', { label, value });

const nativeFullscreen = (label: string) => invokeWindow<boolean>(label, 'plugin:window|is_fullscreen', { label });

async function titlebar(label: string) {
  return browser.tauri.execute(
    () => {
      const header = document.querySelector('main > header')!;
      const spacer = header.firstElementChild!;
      const first = spacer.nextElementSibling!;
      const title = [...header.children].find((node) => node.textContent === 'RAW');
      return {
        fullscreen: document.documentElement.dataset.fullscreen,
        left: first.getBoundingClientRect().left - header.getBoundingClientRect().left,
        reserved: spacer.getBoundingClientRect().width,
        titleLeft: title?.getBoundingClientRect().left,
      };
    },
    withExecuteOptions({ windowLabel: label }),
  );
}

async function layout(label: string, fullscreen: boolean, timeout = 15000) {
  const trafficLights = process.platform === 'darwin' && !fullscreen;
  let last: Awaited<ReturnType<typeof titlebar>> | undefined;
  await browser
    .waitUntil(
      async () => {
        const value = (last = await titlebar(label));
        return (
          value.fullscreen === String(fullscreen) &&
          value.reserved === (trafficLights ? 76 : 0) &&
          Math.abs(value.left - (trafficLights ? 82 : 10)) < 1
        );
      },
      { timeout, timeoutMsg: `Titlebar did not follow fullscreen=${fullscreen} in ${label}` },
    )
    .catch(async (error) => {
      const native = await nativeFullscreen(label).catch(() => 'unavailable');
      throw new Error(`${error.message}. Native fullscreen: ${native}. Titlebar: ${JSON.stringify(last)}`, {
        cause: error,
      });
    });
}

async function enterFullscreen(label: string) {
  await setFullscreen(label, true);
  try {
    await layout(label, true, 4500);
  } catch (error) {
    // macOS can reject a new Space transition while the previous animation ends.
    // A successful native transition with incorrect titlebar state remains a failure.
    if (process.platform !== 'darwin' || (await nativeFullscreen(label))) throw error;
    await setFullscreen(label, true);
    await layout(label, true);
  }
}

export async function fullscreenTitlebar() {
  await $('button=Settings').waitForDisplayed();
  const main = await browser.getWindowHandle();
  let content: string | undefined;
  try {
    await layout(main, false);
    const normal = await titlebar(main);
    await browser.setWindowSize(1100, 750);
    await layout(main, false);
    for (const fullscreen of [true, false, true, false]) {
      if (fullscreen) await enterFullscreen(main);
      else {
        await setFullscreen(main, false);
        await layout(main, false);
      }
      const current = await titlebar(main);
      expect(
        Math.abs(current.titleLeft! - normal.titleLeft! + (process.platform === 'darwin' && fullscreen ? 72 : 0)),
      ).toBeLessThan(1);
    }
    content = await invokeWindow<string>(main, 'new_window', { target: null });
    await browser.waitUntil(async () => (await browser.getWindowHandles()).includes(content!));
    await browser.switchToWindow(content);
    await $('button=Settings').waitForDisplayed();
    await layout(content, false);
    await invokeWindow(content, 'plugin:window|set_focus', { label: content });
    await browser.waitUntil(() => invokeWindow<boolean>(content!, 'plugin:window|is_focused', { label: content }));
    await enterFullscreen(content);
    await layout(main, false);
    await setFullscreen(content, false);
    await layout(content, false);
  } finally {
    if (content) {
      await setFullscreen(content, false);
      await closeContentTestWindow(content);
    }
    await browser.switchToWindow(main);
    await setFullscreen(main, false);
    await layout(main, false);
    await browser.setWindowSize(1440, 900);
  }
}
