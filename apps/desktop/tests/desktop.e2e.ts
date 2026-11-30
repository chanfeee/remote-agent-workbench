import { artifactPath } from './e2e-artifacts';
import { $, browser, expect } from '@wdio/globals';
import { contextAt } from './interaction-controls';
import { sharedAppearanceAndUsage } from './settings-controls';
import { appVersionIndicator } from './version-controls';
import { updateFlow } from './update-flow';
import { restartCloseGuards } from './restart-close';
import { fullscreenTitlebar } from './fullscreen';
import { conversationHeading } from './conversation-heading';
import { invokeWindow } from './invoke';
import { waitForMainWindow } from './e2e-startup';
import type { UpdateSnapshot } from '../src/bridge/updates';

describe('RAW desktop', () => {
  if (process.platform === 'win32') before(waitForMainWindow);
  it(
    'collapses the conversation heading without losing reading position and remembers the window layout',
    conversationHeading,
  );
  it('removes traffic light spacing only while each native window is fullscreen', fullscreenTitlebar);
  it('offers RAW update settings without connecting a server', async () => {
    const label = await browser.getWindowHandle();
    await $('button=Settings').waitForDisplayed();
    await $('button=Settings').click();
    await $('button=Updates').click();
    await $('#update-mode').waitForDisplayed();
    await expect($('button=Check for Updates')).toBeEnabled();
    await expect($('[role=dialog]')).toHaveText(expect.stringContaining('App version'));
    await $('#update-mode').click();
    await $('[role="option"]=Check manually').click();
    await expect($('#update-mode')).toHaveText('Check manually');
    expect((await invokeWindow<UpdateSnapshot>(label, 'update_status')).mode).toBe('manual');
    await $('[role=dialog] button[aria-label=Close]').click();
    await $('button=Settings').click();
    await $('button=Updates').click();
    await expect($('#update-mode')).toHaveText('Check manually');
    await browser.saveScreenshot(artifactPath('updates.png'));
    await invokeWindow<UpdateSnapshot>(label, 'update_configure', { mode: 'notify' });
    await expect($('#update-mode')).toHaveText('Check automatically');
    await $('[role=dialog] button[aria-label=Close]').click();
  });
  it('shows the app version and opens update settings from the sidebar', appVersionIndicator);
  it('asks before updating and restarting without interrupting work automatically', updateFlow);
  it('cancels app restart across windows when edits or unsent messages are retained', restartCloseGuards);
  it('opens a compact native window with both sidebar trees', async () => {
    await $('section[aria-label="Connections and sessions"]').waitForDisplayed();
    await expect($('section[aria-label="Remote files"]')).toBeDisplayed();
    await expect($('button[aria-label="Refresh files"]')).toBeDisabled();
    await expect($('button[aria-label="Refresh files"] svg')).not.toHaveElementClass('spinning');
    await expect($('body')).not.toHaveText(expect.stringContaining('RESOURCE_UNAVAILABLE'));
    await browser.saveScreenshot(artifactPath('light.png'));
    await expect($('[aria-label="Start working"]')).toHaveText(expect.stringContaining('Welcome to RAW'));
    await expect($('button[aria-label="Open a file to show the editor"]')).toBeDisabled();
    await expect($('.editor-pane')).not.toExist();
    await expect($('.terminal-panel')).not.toBeDisplayed();
    await contextAt('.connections .tree-scroll', false);
    await expect($('[role="menuitem"]=Add server…')).toBeDisplayed();
    await browser.keys('Escape');
    await $('[role="menu"]').waitForExist({ reverse: true });
    await contextAt('.file-tree .tree-scroll', false);
    await expect($('[role="menuitem"]=New folder…')).toHaveAttribute('data-disabled');
    await browser.keys('Escape');
    await $('[role="menu"]').waitForExist({ reverse: true });
  });
  it('offers graphical server setup with direct connections as the default', async () => {
    await $('button[aria-label="Add server"]').click();
    await $('[role="dialog"]').waitForDisplayed();
    await expect($('[role="dialog"]')).toHaveText(expect.stringContaining('SSH address'));
    await expect($('input[type="checkbox"]')).not.toBeSelected();
    await $('button[aria-label="Close"]').click();
  });
  it('persists dark appearance and supports collapsing panels', async () => {
    await $('button=Settings').click();
    await $('[role="dialog"]').waitForDisplayed();
    await $('button=Dark').click();
    await expect($('html')).toHaveAttribute('data-theme', 'dark');
    await browser.waitUntil(
      async () =>
        (await browser.tauri.execute(
          async ({ core }) => ((await core.invoke('app_preferences', { patch: null })) as { theme: string }).theme,
        )) === 'dark',
    );
    await browser.saveScreenshot(artifactPath('settings-general-dark.png'));
    await $('[role=dialog] button[aria-label=Close]').click();
    await $('button[aria-label^="Toggle terminal ("]').click();
    await expect($('[role="dialog"]')).toHaveText(expect.stringContaining('Choose a server'));
    await $('button=Cancel').click();
    const settingsBottom = await browser.execute(
      () => document.querySelector('aside > div:last-child')!.getBoundingClientRect().bottom,
    );
    await $('button=Files').click();
    expect(
      await browser.execute(() => document.querySelector('aside > div:last-child')!.getBoundingClientRect().bottom),
    ).toBe(settingsBottom);
    await $('button=Workspaces').click();
    await expect($('section[aria-label="Connections and sessions"] .section-title')).toHaveAttribute(
      'aria-expanded',
      'false',
    );
    await $('button=Files').click();
    expect(
      await browser.execute(
        () =>
          document.querySelector('section[aria-label="Remote files"]')!.getBoundingClientRect().top >=
          document.querySelector('aside')!.getBoundingClientRect().top,
      ),
    ).toBe(true);
    await $('button=Workspaces').click();
    await browser.saveScreenshot(artifactPath('dark.png'));
    await $('button[aria-label^="Toggle sidebar ("]').click();
    await expect($('section[aria-label="Connections and sessions"]')).not.toBeExisting();
    await $('button[aria-label^="Toggle sidebar ("]').click();
  });
  it('shares General preferences across windows and shows local account usage', sharedAppearanceAndUsage);
  it('rejects unknown resource handles through the real application API', async () => {
    const result = await browser.tauri.execute(async ({ core }) => {
      try {
        await core.invoke('terminal_input', { id: 'unowned-resource', bytes: [65] });
        return 'unexpected success';
      } catch (error) {
        return (error as { code: string }).code;
      }
    });
    expect(result).toBe('RESOURCE_UNAVAILABLE');
  });
  it('persists a checked fixture release through Tauri and rejects installation in RAW Test', async () => {
    const label = await browser.getWindowHandle();
    await $('button=Settings').click();
    await $('button=Updates').click();
    await $('button=Check for Updates').waitForEnabled();
    await $('button=Check for Updates').click();
    const prompt = $('h2=Update available');
    await prompt.waitForDisplayed();
    const snapshot = await invokeWindow<UpdateSnapshot>(label, 'update_status');
    expect(snapshot).toMatchObject({ available: true, busy: false, can_install: false, restart_required: false });
    expect(snapshot.last_checked).toBeGreaterThan(0);
    expect(snapshot.path).toMatch(/[\\/]desktop-e2e[\\/]cargo[\\/]debug[\\/]remote-codex-desktop(?:\.exe)?$/);
    await $('button=Later').click();
    await expect($('button=Update App')).toBeDisabled();
    const install = await browser.tauri.execute(async ({ core }) => {
      try {
        const api = window as unknown as { __TAURI__: { core: typeof import('@tauri-apps/api/core') } };
        await core.invoke('update_install', { channel: new api.__TAURI__.core.Channel() });
        return 'unexpected success';
      } catch (error) {
        return (error as { code: string }).code;
      }
    });
    expect(install).toBe('UPDATE_UNMANAGED');
    await browser.refresh();
    await $('button=Settings').waitForDisplayed();
    const restored = await invokeWindow<UpdateSnapshot>(label, 'update_status');
    expect(restored).toMatchObject({ latest: snapshot.latest, last_checked: snapshot.last_checked, available: true });
  });
});
