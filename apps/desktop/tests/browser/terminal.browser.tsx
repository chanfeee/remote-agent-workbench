import { Tooltip } from 'radix-ui';
import { useCallback, useState } from 'react';
import { beforeEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import type { AppEvent } from '../../src/bridge/types';
import { TerminalPanel, type TerminalTab } from '../../src/terminal/TerminalPanel';
import { render } from './render';
import '../../src/styles/editor.css';

const bridge = vi.hoisted(() => ({
  invoke: vi.fn(),
  listeners: new Set<(event: AppEvent) => unknown>(),
}));
vi.mock(import('../../src/bridge/client'), async (original) => ({
  ...(await original()),
  call: bridge.invoke,
  listen: (fn: (event: AppEvent) => unknown) => {
    bridge.listeners.add(fn);
    return () => {
      bridge.listeners.delete(fn);
    };
  },
}));
beforeEach(() => {
  bridge.invoke.mockReset().mockResolvedValue(undefined);
});
const tab = (id: string, server = 'fixture'): TerminalTab => ({
  id,
  server,
  workspace: 'fixture-workspace',
  path: '/project',
  title: id,
  closed: false,
});

function mountTerminal(initialTabs: TerminalTab[], server: string | null = 'fixture') {
  const select = vi.fn();
  const close = vi.fn();
  const create = vi.fn();
  const reconnect = vi.fn();
  const rename = vi.fn();
  const hide = vi.fn();
  const ended = vi.fn();
  const report = vi.fn();
  function Fixture() {
    const [tabs, setTabs] = useState(initialTabs);
    const [active, setActive] = useState(tabs[0]?.id ?? null);
    const [visible, setVisible] = useState(true);
    const onEnded = useCallback((id: string) => {
      ended(id);
      setTabs((previous) => previous.map((tab) => (tab.id === id ? { ...tab, closed: true } : tab)));
    }, []);
    return (
      <div style={{ height: 350, width: 720 }}>
        <Tooltip.Provider>
          {visible && (
            <TerminalPanel
              tabs={tabs}
              visible
              server={server}
              selected={active}
              dark={false}
              onSelect={(id) => {
                select(id);
                setActive(id);
              }}
              onNew={create}
              onClose={close}
              onReconnect={reconnect}
              onRename={(id, title) => {
                rename(id, title);
                setTabs((previous) => previous.map((tab) => (tab.id === id ? { ...tab, title } : tab)));
              }}
              onHide={() => {
                hide();
                setVisible(false);
              }}
              onEnded={onEnded}
              report={report}
            />
          )}
        </Tooltip.Provider>
      </div>
    );
  }
  render(<Fixture />);
  return { select, close, create, reconnect, rename, hide, ended, report };
}

it('filters terminal tabs by server and routes select, close, new and minimize controls', async () => {
  const { select, close, create, hide } = mountTerminal([
    tab('First shell'),
    tab('Second shell'),
    tab('Other shell', 'other'),
  ]);
  await expect.element(page.getByRole('button', { name: 'Other shell' })).not.toBeInTheDocument();
  await page.getByRole('button', { name: 'Second shell' }).click();
  expect(select).toHaveBeenCalledExactlyOnceWith('Second shell');
  await page.getByRole('button', { name: 'Close terminal' }).nth(1).click();
  expect(close).toHaveBeenCalledExactlyOnceWith('Second shell');
  await page.getByRole('button', { name: 'New terminal' }).click();
  expect(create).toHaveBeenCalledOnce();
  await page.getByRole('button', { name: 'Minimize terminal' }).click();
  await expect.element(page.getByRole('region', { name: 'Remote terminal' })).not.toBeInTheDocument();
  expect(hide).toHaveBeenCalledOnce();
});

it('encodes terminal keyboard input for the selected fixture tab and handles an end event', async () => {
  const shell = tab('fake-shell');
  const { ended, reconnect, report } = mountTerminal([shell]);
  const input = page.getByLabelText('Terminal input');
  await expect.element(input).toHaveFocus();
  await userEvent.keyboard('a');
  await expect
    .poll(() =>
      bridge.invoke.mock.calls.some(
        ([name, args]) => name === 'terminal_input' && args.id === 'fake-shell' && args.bytes[0] === 97,
      ),
    )
    .toBe(true);
  for (const listener of bridge.listeners)
    await listener({ kind: 'terminal', id: 'fake-shell', event: { type: 'closed', code: 0 } });
  await expect.element(page.getByText('Disconnected', { exact: true })).toBeVisible();
  expect(ended).toHaveBeenCalledExactlyOnceWith('fake-shell');
  await page.getByRole('button', { name: 'Reconnect' }).click();
  expect(reconnect).toHaveBeenCalledExactlyOnceWith({ ...shell, closed: true });
  expect(report).not.toHaveBeenCalled();
});

it('finds and highlights terminal output without capturing workspace search', async () => {
  const shell = tab('Search shell');
  mountTerminal([shell]);
  const terminal = page.getByLabelText('Terminal input');
  const search = page.getByRole('search', { name: 'Terminal output' });
  const query = search.getByRole('textbox', { name: 'Find in terminal' });
  await expect.element(terminal).toHaveFocus();
  await userEvent.keyboard('{Meta>}{Shift>}F{/Shift}{/Meta}');
  await expect.element(search).not.toBeInTheDocument();
  await userEvent.keyboard('{Meta>}f{/Meta}');
  await expect.element(query).toHaveFocus();

  for (const listener of bridge.listeners)
    await listener({
      kind: 'terminal',
      id: shell.id,
      event: { type: 'output', bytes: [...new TextEncoder().encode('needle first\r\nunrelated\r\nneedle second')] },
    });
  await query.fill('needle');
  const status = search.getByRole('status');
  const highlight = () => document.querySelector<HTMLElement>('.xterm-selection > div');
  const highlightTop = () => Number.parseFloat(highlight()?.style.top ?? '');
  await expect.element(status).toHaveTextContent('1 of 2');
  await expect.poll(highlightTop).toBeGreaterThanOrEqual(0);
  const firstRow = highlightTop();
  await search.getByRole('button', { name: 'Next match' }).click();
  await expect.element(status).toHaveTextContent('2 of 2');
  await expect.poll(highlightTop).toBeGreaterThan(firstRow);
  await search.getByRole('button', { name: 'Previous match' }).click();
  await expect.element(status).toHaveTextContent('1 of 2');
  await expect.poll(highlightTop).toBe(firstRow);

  await userEvent.keyboard('{Escape}');
  await expect.element(search).not.toBeInTheDocument();
  await expect.poll(highlight).toBeNull();
  await expect.element(terminal).toHaveFocus();
  await page.getByRole('button', { name: 'Find in terminal' }).click();
  await expect.element(query).toHaveFocus();
});

it('renames a terminal with F2 and cancels a double-click rename with Escape', async () => {
  const { rename } = mountTerminal([tab('Shell')]);
  await page.getByRole('button', { name: 'Shell', exact: true }).click();
  await userEvent.keyboard('{F2}');
  const name = page.getByRole('textbox', { name: 'Terminal tab name' });
  await expect.element(name).toHaveValue('Shell');
  await name.fill('Build shell');
  await userEvent.keyboard('{Enter}');
  expect(rename).toHaveBeenCalledExactlyOnceWith('Shell', 'Build shell');

  const renamed = page.getByRole('button', { name: 'Build shell', exact: true });
  await renamed.dblClick();
  await expect.element(name).toHaveValue('Build shell');
  await name.fill('Discarded title');
  await userEvent.keyboard('{Escape}');
  await expect.element(renamed).toBeVisible();
  expect(rename).toHaveBeenCalledOnce();
});

it('increases, decreases and resets terminal font size within 10–22 px', async () => {
  mountTerminal([tab('Font shell')]);
  const decrease = page.getByRole('button', { name: 'Decrease terminal font size' });
  const increase = page.getByRole('button', { name: 'Increase terminal font size' });
  const reset = (size: number) => page.getByRole('button', { name: `Reset terminal font size (${size} px)` });
  await expect.element(reset(12)).toBeVisible();
  await decrease.click();
  await expect.element(reset(11)).toBeVisible();
  await decrease.click();
  await expect.element(reset(10)).toBeVisible();
  await expect.element(decrease).toBeDisabled();

  await reset(10).click();
  await expect.element(reset(12)).toBeVisible();
  await increase.click();
  await expect.element(reset(13)).toBeVisible();
  for (let size = 13; size < 22; size++) await increase.click();
  await expect.element(reset(22)).toBeVisible();
  await expect.element(increase).toBeDisabled();
  await reset(22).click();
  await expect.element(reset(12)).toBeVisible();
});
