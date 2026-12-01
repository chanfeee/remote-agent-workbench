import { useRef, useState } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { call } from '../../src/bridge/client';
import type { ComposerReference } from '../../src/bridge/session';
import { suggestions } from '../../src/chat/commands';
import { retainReferences, useFileCompletion } from '../../src/chat/composer/useFileCompletion';
import { entry } from './fixtures';
import { render } from './render';
import '../../src/styles/composer.css';

vi.mock(import('../../src/bridge/client'), async (original) => ({ ...(await original()), call: vi.fn() }));
const invoke = vi.mocked(call);
const context = 'mention-fixture';
const sessionId = 'thread-fixture';
const references: ComposerReference[] = [
  { kind: 'app', name: 'Calendar', path: 'app://calendar-primary' },
  { kind: 'app', name: 'Calendar', path: 'app://calendar-secondary' },
  { kind: 'plugin', name: 'GitHub', path: 'plugin://github@official' },
  { kind: 'plugin', name: 'Browser', path: 'plugin://browser@openai-bundled' },
  { kind: 'subagent', name: 'reviewer', path: 'subagent://reviewer' },
  { kind: 'thread', name: 'Research notes', path: 'thread://thread-2' },
  { kind: 'resource', name: 'Release notes', path: 'mcp-resource://server/release-notes' },
];
const skills: ComposerReference[] = [{ kind: 'skill', name: 'build', path: '/fixture/skills/build/SKILL.md' }];
const pastedTab =
  'plugin://browser@openai-bundled?mention=tab-v1&browserId=iab-42&tabId=tab-7&title=Example%20page&url=https%3A%2F%2Fexample.com%2F';

beforeEach(() => {
  invoke.mockReset();
  invoke.mockImplementation((command, args) => {
    const payload = (args ?? {}) as Record<string, string>;
    if (command === 'file_find') {
      const query = payload.query.toLowerCase();
      return Promise.resolve({
        paths: !query || query.includes('src') ? ['src/main.ts'] : [],
        next_cursor: null,
        truncated: false,
      }) as never;
    }
    if (command === 'file_list') {
      const path = payload.path;
      const entries =
        path === ''
          ? [entry('src'), entry('README.md', false)]
          : path === 'src'
            ? [entry('src/lib'), entry('src/main.ts', false)]
            : [];
      return Promise.resolve({ entries, truncated: false }) as never;
    }
    if (command === 'composer_catalog') {
      return Promise.resolve({ items: payload.kind === 'skills' ? skills : references, warnings: [] }) as never;
    }
    return Promise.resolve(undefined) as never;
  });
});
afterEach(() => vi.useRealTimers());

function mount(text = '', fileContext: string | null = context) {
  function Fixture() {
    const input = useRef<HTMLTextAreaElement>(null);
    const [draft, setDraft] = useState(text);
    const [selected, setSelected] = useState<ComposerReference[]>([]);
    const completion = useFileCompletion({
      context: fileContext ?? undefined,
      sessionId,
      text: draft,
      input,
      setDraft,
      references: selected,
      setReferences: setSelected,
    });
    const commands = suggestions(draft, completion.referenceCommands);
    return (
      <>
        {completion.menu}
        {!!commands.length && (
          <div role="listbox" aria-label="Dynamic skill commands">
            {commands.map((command) => (
              <button
                key={command.name}
                type="button"
                role="option"
                onMouseDown={(event) => event.preventDefault()}
                onClick={() => {
                  setDraft(command.insertText ?? `/${command.name}`);
                  if (command.reference && !selected.some((item) => item.path === command.reference?.path)) {
                    setSelected([...selected, command.reference]);
                  }
                }}
              >
                {command.name}
              </button>
            ))}
          </div>
        )}
        <output data-testid="selected-references">{JSON.stringify(selected)}</output>
        <textarea
          ref={input}
          aria-label="Test composer"
          value={draft}
          onSelect={(event) => completion.selection(event.currentTarget)}
          onFocus={(event) => completion.selection(event.currentTarget)}
          onChange={(event) => {
            setDraft(event.currentTarget.value);
            completion.selection(event.currentTarget);
            completion.reset();
          }}
          onCompositionStart={() => completion.setComposing(true)}
          onCompositionEnd={(event) => {
            completion.setComposing(false);
            completion.selection(event.currentTarget);
          }}
          onKeyDown={(event) => {
            if (!event.nativeEvent.isComposing) completion.onKey(event);
          }}
        />
      </>
    );
  }
  render(<Fixture />);
  return page.getByRole('textbox', { name: 'Test composer' });
}

function selectedReferences() {
  return JSON.parse(page.getByTestId('selected-references').element().textContent ?? '[]') as ComposerReference[];
}

it('combines files, folders, apps, plugins, skills, subagents, threads, and MCP resources with distinct source labels', async () => {
  const input = mount();
  await input.click();
  await userEvent.keyboard('@');
  const list = page.getByRole('listbox', { name: 'Workspace files' });
  await expect.element(list.getByRole('option', { name: /Calendar.*App.*app:\/\/calendar-primary/u })).toBeVisible();
  await expect.element(list.getByText('app://calendar-secondary')).toBeVisible();
  await expect.element(list.getByRole('option', { name: /GitHub.*Plugin/u })).toBeVisible();
  await expect.element(page.getByText('Subagent')).toBeVisible();
  await expect.element(page.getByText('Thread')).toBeVisible();
  await expect.element(page.getByText('MCP resource')).toBeVisible();
  await expect.element(list.getByRole('option', { name: /src.*Folder/u })).toBeVisible();
  expect(invoke).toHaveBeenCalledWith('composer_catalog', { sessionId, context, kind: 'mentions' });
  expect(invoke).toHaveBeenCalledWith('composer_catalog', { sessionId, context, kind: 'skills' });
  expect(invoke).toHaveBeenCalledWith('file_list', { context, path: '' });
});

it('adds only an explicitly selected reference and removes it when its exact token is edited away', async () => {
  const input = mount();
  await input.click();
  await userEvent.keyboard('@Cal');
  await userEvent.keyboard('{Enter}');
  await expect.element(input).toHaveValue('@Calendar ');
  expect(selectedReferences()).toEqual([references[0]]);

  await input.fill('@CalendarX');
  await expect.poll(selectedReferences).toEqual([]);

  await input.fill('@Calendar');
  await expect.poll(selectedReferences).toEqual([]);
});

it('disambiguates same-name app mentions with their native source paths', async () => {
  const input = mount();
  await input.click();
  await userEvent.keyboard('@Cal');
  const list = page.getByRole('listbox', { name: 'Workspace files' });
  await expect.element(list.getByText('app://calendar-secondary')).toBeVisible();
  await userEvent.keyboard('{ArrowDown}');
  await expect
    .element(list.getByRole('option', { name: /Calendar.*app:\/\/calendar-secondary/u }))
    .toHaveAttribute('aria-selected', 'true');
  await userEvent.keyboard('{Enter}');
  await expect.element(input).toHaveValue('@Calendar ');
  expect(selectedReferences()).toEqual([references[1]]);
});

it('requires explicit selection to convert a recognized pasted browser tab link into a tab reference', async () => {
  const input = mount();
  await input.fill(pastedTab);
  const list = page.getByRole('listbox', { name: 'Workspace files' });
  await expect.element(list.getByRole('option', { name: /Example page.*Browser tab/u })).toBeVisible();
  await userEvent.keyboard('{Enter}');
  await expect.element(input).toHaveValue('@Example page ');
  expect(selectedReferences()).toEqual([{ kind: 'tab', name: 'Example page', path: pastedTab }]);
  expect(invoke).toHaveBeenCalledWith('composer_catalog', { sessionId, context, kind: 'mentions' });
});

it('inserts a selected skill with `$` and exposes native skills in the slash discovery list', async () => {
  const input = mount();
  await input.click();
  await userEvent.keyboard('$bu');
  const list = page.getByRole('listbox', { name: 'Workspace files' });
  await expect.element(list.getByRole('option', { name: /build.*Skill/u })).toBeVisible();
  await userEvent.keyboard('{Enter}');
  await expect.element(input).toHaveValue('$build ');
  expect(selectedReferences()).toEqual([skills[0]]);

  await input.fill('/bu');
  const commands = page.getByRole('listbox', { name: 'Dynamic skill commands' });
  await expect.element(commands.getByRole('option', { name: 'build' })).toBeVisible();
  await commands.getByRole('option', { name: 'build' }).click();
  await expect.element(input).toHaveValue('$build ');
  expect(selectedReferences()).toEqual([skills[0]]);
  expect(invoke).toHaveBeenCalledWith('composer_catalog', { sessionId, context, kind: 'skills' });
});

it('offers nearby folders from file_list and completes a selected folder with a trailing slash', async () => {
  const input = mount();
  await input.click();
  await userEvent.keyboard('@src/');
  const list = page.getByRole('listbox', { name: 'Workspace files' });
  await expect.element(list.getByRole('option', { name: /src\/lib.*Folder/u })).toBeVisible();
  expect(invoke).toHaveBeenCalledWith('file_list', { context, path: 'src' });
  await userEvent.keyboard('{ArrowDown}');
  await userEvent.keyboard('{Enter}');
  await expect.element(input).toHaveValue('@src/lib/');
});

it('does not search workspace files without a context and preserves IME composition', async () => {
  const input = mount('', null);
  await input.click();
  const element = input.element();
  element.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
  await input.fill('$bu');
  expect(invoke).not.toHaveBeenCalledWith('composer_catalog', expect.objectContaining({ kind: 'skills' }));
  element.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true, data: '$bu' }));
  await expect
    .element(page.getByRole('listbox', { name: 'Workspace files' }).getByRole('option', { name: /build/u }))
    .toBeVisible();
  expect(invoke).toHaveBeenCalledWith('composer_catalog', { sessionId, context: null, kind: 'skills' });

  await input.fill('@Git');
  await expect.element(page.getByRole('listbox', { name: 'Workspace files' })).toBeVisible();
  expect(invoke).not.toHaveBeenCalledWith('file_find', expect.anything());
  expect(invoke).not.toHaveBeenCalledWith('file_list', expect.anything());
});

it('keeps selected reference matching at a token boundary', () => {
  const [calendar] = references;
  expect(retainReferences([calendar], '@CalendarX')).toEqual([]);
  expect(retainReferences([calendar], 'Use @Calendar, please')).toEqual([calendar]);
  expect(retainReferences([calendar], 'The pasted text says @CalendarX')).toEqual([]);
});
