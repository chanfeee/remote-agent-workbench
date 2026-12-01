import { $, expect } from '@wdio/globals';
import { mkdirSync, readFileSync, writeFileSync, unlinkSync } from 'node:fs';
import path from 'node:path';
import { invokeWindow } from './invoke';
import type { HostCatalog, HostAction, HostResult } from '../src/bridge/composerHost';

const promptText = 'Explain the selected file "first.txt" in this fixture.';
const skillBody = 'RAW_SKILL_BODY_241: Return one sentence describing the test fixture.';

// Insert the token as one WebKit editing operation, as when pasting a command.
// Per-character WebDriver replacement can interleave with the draft-to-session DOM swap.
async function enterCommand(text: string) {
  const inserted = await browser.execute((text) => {
    const input = document.querySelector<HTMLTextAreaElement>('textarea[aria-label="Message Codex"]');
    if (!input) return false;
    input.focus();
    input.select();
    return document.execCommand('insertText', false, text);
  }, text);
  expect(inserted).toBe(true);
  await expect($('textarea[aria-label="Message Codex"]')).toHaveValue(text);
}

export function prepareComposer(home: string) {
  const prompts = path.join(home, 'prompts');
  const skill = path.join(home, 'skills', 'raw-composer-fixture');
  mkdirSync(prompts, { recursive: true });
  mkdirSync(skill, { recursive: true });
  writeFileSync(
    path.join(prompts, 'fixture.md'),
    '---\ndescription: Explain a fixture file\nargument-hint: FILE=path\n---\nExplain the selected file "$FILE" in this fixture.',
  );
  writeFileSync(
    path.join(skill, 'SKILL.md'),
    '---\nname: raw-composer-fixture\ndescription: A test skill available in the isolated desktop.\n---\n' + skillBody,
  );
}

export async function composerAcceptance() {
  await $('button[aria-label="Session mode"]').click();
  await $('.mode-menu').$('button*=Code').click();
  const input = $('textarea[aria-label="Message Codex"]');
  const send = $('button[aria-label="Send message"]');
  await enterCommand('/prompts:fixt');
  await $('.slash-menu').$('button*=/prompts:fixture').click();
  await input.addValue('FILE=first.txt');
  await send.click();
  await expect($('.messages')).toHaveText(expect.stringContaining('Fixture received the custom prompt.'));
  await $('.working').waitForExist({ reverse: true });
  const id = await $('footer[data-session-id]').getAttribute('data-session-id');
  if (!id) throw new Error('The fixture chat did not return a session ID.');

  await enterCommand('$raw-composer');
  await $('.file-completions').$('button*=raw-composer-fixture').click();
  await input.addValue(' use this skill.');
  await send.click();
  await expect($('.messages')).toHaveText(expect.stringContaining('Fixture received the selected skill.'));
  await $('.working').waitForExist({ reverse: true });
  await enterCommand('@Fixture');
  await $('.file-completions').$('button*=Fixture Space page').click();
  await input.addValue(' @Fixture');
  await $('.file-completions').$('button*=Fixture research history').click();
  await input.addValue(' @Fixture');
  await $('.file-completions').$('button*=Fixture tab').click();
  await input.addValue(' summarize these objects');
  await send.click();
  await expect($('.messages')).toHaveText(expect.stringContaining('Fixture received the two host objects.'));
  await $('.working').waitForExist({ reverse: true });

  await enterCommand('@Fixture');
  await $('.file-completions').$('button*=Fixture tab').click();
  const stale = path.join(process.env.REMOTE_CODEX_E2E_RUN!, 'composer-host', 'tab-closed');
  writeFileSync(stale, 'synthetic tab was closed');
  try {
    await send.click();
    await expect($('.inline-error')).toHaveText(expect.stringContaining('tab snapshot is stale'));
    await expect(input).toHaveValue(expect.stringContaining('@Fixture tab'));
  } finally {
    unlinkSync(stale);
  }
  const label = await browser.getWindowHandle();
  const catalog = await invokeWindow<HostCatalog>(label, 'host_catalog', { sessionId: id, context: null });
  expect(catalog.commands).toEqual(expect.arrayContaining(['cloud', 'cloud-environment', 'local', 'chat', 'pet']));
  const perform = (request: HostAction) =>
    invokeWindow<HostResult>(label, 'host_action', { sessionId: id, context: null, request });
  await enterCommand('/cloud-environment');
  await $('.slash-menu').$('button*=/cloud-environment').click();
  const dialog = $('[role="dialog"]');
  await dialog.$('input[value="fixture-cloud"]').click();
  await dialog.$('button=Use environment').click();
  await enterCommand('/cloud');
  await $('#command-cloud').click();
  await expect(dialog).toHaveText(expect.stringContaining('Opened cloud fixture'));
  const message = dialog.$('textarea[aria-label="Message host"]');
  await message.setValue('isolated cloud acceptance');
  const offline = path.join(process.env.REMOTE_CODEX_E2E_RUN!, 'composer-host', 'disconnect');
  writeFileSync(offline, 'fixture disconnected before reading the message');
  try {
    await dialog.$('button=Send').click();
    await expect(dialog).toHaveText(expect.stringContaining('desktop host exited'));
    await expect(message).toHaveValue('isolated cloud acceptance');
  } finally {
    unlinkSync(offline);
  }
  await dialog.$('button=Send').click();
  await expect(dialog).toHaveText(expect.stringContaining('cloud fixture received: isolated cloud acceptance'));
  await dialog.$('button=Close chat').click();

  for (const [mode, target] of [
    ['local', 'fixture-project'],
    ['chat', undefined],
  ] as const) {
    const result = await perform({ action: 'open', mode, target });
    const chat = result.chat;
    if (!chat) throw new Error('Missing host chat');
    expect((await perform({ action: 'send', chat, text: 'isolated acceptance' })).text).toBe(
      mode + ' fixture received: isolated acceptance',
    );
    await perform({ action: 'close', chat });
  }
  expect((await perform({ action: 'pet' })).awake).toBe(true);
  expect((await perform({ action: 'pet' })).awake).toBe(false);

  await enterCommand('/side');
  await $('.slash-menu').$('button*=/side').click();
  await $('button=Return to parent chat').waitForDisplayed({ timeout: 30000 });
  const sideId = await $('footer[data-session-id]').getAttribute('data-session-id');
  expect(sideId).not.toBe(id);
  await enterCommand('Ask the temporary side fixture about the parent.');
  await send.click();
  await expect($('.messages')).toHaveText(expect.stringContaining('Fixture answered in the temporary side chat.'));
  await $('button=Return to parent chat').click();
  await expect($('footer[data-session-id]')).toHaveAttribute('data-session-id', id);
  await expect($('.messages')).not.toHaveText(expect.stringContaining('Fixture answered in the temporary side chat.'));
  await enterCommand('/review');
  await $('#command-review').click();
  await expect($('.messages')).toHaveText(expect.stringContaining('Fixture review completed.'));
  await $('.working').waitForExist({ reverse: true });
  expect((await $('.messages').getText()).split('Fixture review completed.')).toHaveLength(2);
  await enterCommand('/compact');
  await $('#command-compact').click();
  await $('.tool[data-kind="contextCompaction"][data-status="completed"]').waitForExist({ timeout: 30000 });
  return id;
}

export function verifyComposerRequests(file: string) {
  type Input = { role?: string; content?: { text?: string }[] };
  const requests: { input: Input[] }[] = JSON.parse(readFileSync(file, 'utf8'));
  const latestUserParts = requests.map(({ input }) =>
    input
      .filter((item) => item.role === 'user')
      .at(-1)
      ?.content?.map((part) => part.text)
      .join('\n'),
  );
  expect(latestUserParts.length).toBeGreaterThanOrEqual(5);
  expect(latestUserParts[0]).toBe(promptText);
  expect(latestUserParts[1]).toContain(skillBody);
  for (const marker of ['FIXTURE_CHAT_OBJECT_51', 'FIXTURE_SPACE_OBJECT_62', 'FIXTURE_TAB_CONTENT_73']) {
    expect(latestUserParts[2]).toContain(marker);
    expect(latestUserParts[0]).not.toContain(marker);
    expect(latestUserParts[1]).not.toContain(marker);
  }
  expect(latestUserParts[3]).toBe('Ask the temporary side fixture about the parent.');
}
