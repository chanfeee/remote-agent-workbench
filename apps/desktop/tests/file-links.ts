import { $, browser, expect } from '@wdio/globals';
import { enterEditorText } from './editor-input';

declare global {
  interface Window {
    linkFixture: {
      reads: { context: string; path: string }[];
      roots: { server: string; path: string }[];
      closed: string[];
      external: string[];
      release?: () => void;
      restore: () => void;
    };
  }
}

export async function fileLinks() {
  await browser.setWindowSize(1440, 1000);
  await browser.execute(() => {
    const original = window.fetch;
    const state = (window.linkFixture = {
      reads: [],
      roots: [],
      closed: [],
      external: [],
      restore: () => {
        window.fetch = original;
      },
    } as Window['linkFixture']);
    window.fetch = async (input, init) => {
      const url = new URL(
        typeof input === 'string' ? input : input instanceof URL ? input.href : input.url,
        location.href,
      );
      if (
        (url.protocol !== 'ipc:' && url.origin !== 'http://ipc.localhost') ||
        !['/workspace_open', '/file_read', '/external_link', '/file_context_open', '/file_context_close'].includes(
          url.pathname,
        )
      )
        return original.call(window, input, init);
      const args = JSON.parse(init!.body as string);
      let result: unknown = null;
      let failed = false;
      if (url.pathname === '/workspace_open') {
        const id = args.path.endsWith('/sibling') ? 'sibling' : args.server;
        result = { id, server: args.server, path: args.path };
      }
      if (url.pathname === '/file_context_open') {
        state.roots.push({ server: args.server, path: args.path });
        result = { id: 'external-files', server: args.server, path: args.path, kind: 'server' };
      }
      if (url.pathname === '/file_context_close') state.closed.push(args.id);
      if (url.pathname === '/external_link') state.external.push(args.url);
      if (url.pathname === '/file_read') {
        state.reads.push(args);
        if (args.path === 'delayed.md')
          await new Promise<void>((resolve) => {
            state.release = resolve;
          });
        failed = args.path === 'missing.md' || args.path.startsWith('decision.md:');
        result = failed
          ? { code: 'FILE_NOT_FOUND', message: 'Fixture file not found.' }
          : { path: args.path, text: `${args.context}: ${args.path}`, revision: 'fixture' };
      }
      return new Response(JSON.stringify(result), {
        headers: { 'Content-Type': 'application/json', 'Tauri-Response': failed ? 'error' : 'ok' },
      });
    };
  });
  await $('button=Fixture links').click();
  try {
    await $('button=Open alpha').click();
    await $('a=Absolute').waitForDisplayed();
    await $('a=Absolute').click();
    await expect($('.editor-file-path')).toHaveText('/home/fixture/project/decision.md');
    await expect($('.monaco-editor .view-lines')).toHaveText(expect.stringMatching(/alpha:\sdecision\.md/));
    // A second spelling of the same file must preserve unsaved editor content.
    await enterEditorText('draft');
    await expect($('.monaco-editor .view-lines')).toHaveText(expect.stringContaining('draft'));
    await $('a=Relative').click();
    await expect($('.monaco-editor .view-lines')).toHaveText(expect.stringContaining('draft'));
    for (const link of ['With line', 'Relative with line']) {
      await $(`a=${link}`).click();
      await expect($('.monaco-editor .view-lines')).toHaveText(expect.stringContaining('draft'));
    }
    expect(await browser.execute(() => window.linkFixture.reads.length)).toBe(1);
    await $('a=Encoded').click();
    await expect($('.editor-file-path')).toHaveText('/home/fixture/project/中文 file.md');
    await expect($('.monaco-editor .view-lines')).toHaveText(expect.stringMatching(/中文\sfile\.md/));
    await $('a=Outside').click();
    await expect($('.editor-file-path')).toHaveText('/home/fixture/private.md');
    await expect($('.monaco-editor .view-lines')).toHaveText(expect.stringMatching(/external-files:\sprivate\.md/));
    await enterEditorText('external draft');
    await $('a=Outside with line').click();
    await expect($('.monaco-editor .view-lines')).toHaveText(expect.stringMatching(/external\s+draft/));
    expect(await browser.execute(() => window.linkFixture.roots)).toEqual([{ server: 'alpha', path: '/home/fixture' }]);
    await $('button=Open sibling').click();
    await expect($('#link-session')).toHaveText('sibling');
    await expect($('button[role="tab"][title$="/private.md"]')).not.toExist();
    await $('button=Open alpha').click();
    await expect($('.editor-file-path')).toHaveText('/home/fixture/private.md');
    await expect($('.monaco-editor .view-lines')).toHaveText(expect.stringMatching(/external\s+draft/));
    await $('button[aria-label="Close private.md"]').click();
    await browser.waitUntil(() => browser.execute(() => window.linkFixture.closed.includes('external-files')));
    await $('a=Root directory').click();
    await expect($('#link-error')).toHaveText('This link points to a directory, not a file.');
    await $('a=Workspace directory').click();
    await expect($('#link-error')).toHaveText('This link points to the workspace directory, not a file.');
    for (const link of ['Local URL', 'Script URL', 'Other Tauri']) await expect($(`a=${link}`)).not.toExist();
    expect(await browser.execute(() => window.linkFixture.reads.length)).toBe(3);
    await $('a=Website').click();
    expect(await browser.execute(() => window.linkFixture.external)).toEqual(['https://example.com/reference']);
    await $('a=Missing').click();
    await expect($('.editor-pane')).toHaveText(expect.stringContaining('Fixture file not found.'));
    await expect($('.editor-pane').$('button=Retry')).toBeDisplayed();
    await $('a=Delayed').click();
    await browser.waitUntil(() => browser.execute(() => Boolean(window.linkFixture.release)));
    await $('button=Open beta').click();
    await expect($('#link-session')).toHaveText('beta');
    await $('a=Absolute').click();
    await expect($('.monaco-editor .view-lines')).toHaveText(expect.stringMatching(/beta:\sdecision\.md/));
    await browser.execute(() => window.linkFixture.release!());
    await $('button=Open alpha').click();
    await expect($('#link-session')).toHaveText('alpha');
    await expect($('.monaco-editor .view-lines')).toHaveText(expect.stringMatching(/alpha:\sdelayed\.md/));
    await $('button=Open beta').click();
    await expect($('#link-session')).toHaveText('beta');
    await expect($('.monaco-editor .view-lines')).toHaveText(expect.stringMatching(/beta:\sdecision\.md/));
    await $('button=Open alpha').click();
    await expect($('#link-session')).toHaveText('alpha');
    await $('a=Relative').click();
    await expect($('.monaco-editor .view-lines')).toHaveText(expect.stringContaining('draft'));
    await browser.setWindowSize(1000, 900);
    await $('a=Summary').click();
    await expect($('.editor-file-path')).toHaveText('/home/fixture/project/program/5/result_A4/summary.md');
    await expect($('.editor-pane')).toBeDisplayed();
    await expect($('.monaco-editor .view-lines')).toHaveText(expect.stringContaining('program/5/result_A4/summary.md'));
    for (const width of [900, 1440]) {
      await browser.setWindowSize(width, 900);
      await expect($('.editor-pane')).toBeDisplayed();
      await expect($('section[aria-label="Conversation"]')).toBeDisplayed();
      await expect($('[role="separator"][aria-label="Resize editor"]')).toBeDisplayed();
    }
    // A wide window can still have little room after expanding its sidebar.
    await browser.execute(() => {
      const content = document.querySelector('.editor-pane')!.parentElement!.parentElement!;
      content.style.width = '600px';
    });
    await browser.waitUntil(() =>
      browser.execute(() => {
        const editor = document.querySelector('.editor-pane')!;
        const content = editor.parentElement!.parentElement!;
        const bounds = content.getBoundingClientRect();
        const path = editor.querySelector('.editor-file-path')!;
        const pane = editor.getBoundingClientRect();
        const pathBounds = path.getBoundingClientRect();
        const chat = content.querySelector('.chat')!.getBoundingClientRect();
        return (
          chat.width > 0 &&
          pane.width > 0 &&
          chat.left >= bounds.left &&
          pane.right <= bounds.right + 1 &&
          pathBounds.width > 0 &&
          pathBounds.left >= pane.left - 1 &&
          pathBounds.right <= pane.right + 1 &&
          path.scrollWidth <= path.clientWidth
        );
      }),
    );
  } finally {
    await browser.execute(() => {
      window.linkFixture.release?.();
      window.linkFixture.restore();
    });
    await $('button=Fixture links').click();
  }
}
