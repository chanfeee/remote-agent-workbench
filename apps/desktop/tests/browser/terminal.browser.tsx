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
              onRename={rename}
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
  return { select, close, create, hide, ended, report };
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
  const { ended, report } = mountTerminal([tab('fake-shell')]);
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
  expect(report).not.toHaveBeenCalled();
});
