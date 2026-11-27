import { useState } from 'react';
import { expect, it, onTestFinished, vi } from 'vitest';
import { page } from 'vitest/browser';
import { initialChat, type Message } from '../../src/chat/state';
import { useConversationScroll } from '../../src/chat/useConversationScroll';
import { installScrollbars } from '../../src/ui/scroll/controller';
import { render } from './render';
import '../../src/ui/scroll/scroll.css';

const ignoreScrollUpdate = () => {};

function moveTo(target: Element, x: number, y: number) {
  const bounds = target.getBoundingClientRect();
  target.dispatchEvent(
    new PointerEvent('pointermove', {
      bubbles: true,
      pointerType: 'mouse',
      clientX: bounds.left + x,
      clientY: bounds.top + y,
    }),
  );
}

it('reveals only the approached scrollbar and keeps ordinary scrolling from revealing it', async () => {
  render(
    <section aria-label="Fixture scroller" style={{ width: 160, height: 100, overflow: 'auto' }}>
      <div style={{ width: 600, height: 600 }}>Scroll fixture</div>
    </section>,
  );
  onTestFinished(installScrollbars(document));
  const scroll = page.getByRole('region', { name: 'Fixture scroller' });
  await expect.element(scroll).toBeVisible();
  const element = scroll.element();
  moveTo(element, 55, 40);
  element.scrollTop = 80;
  await expect.element(scroll).not.toHaveAttribute('data-scroll-y');
  moveTo(element, 157, 40);
  await expect.element(scroll).toHaveAttribute('data-scroll-y');
  await expect.element(scroll).not.toHaveAttribute('data-scroll-x');
  moveTo(element, 50, 97);
  await expect.element(scroll).toHaveAttribute('data-scroll-x');
  await expect.element(scroll).not.toHaveAttribute('data-scroll-y');
});

it('keeps the outer scrollbar hidden when the pointer belongs to a nested scroll surface', async () => {
  render(
    <section aria-label="Outer scroller" style={{ height: 110, width: 170, overflow: 'auto' }}>
      <section aria-label="Inner scroller" style={{ height: 85, width: 100, overflow: 'auto', marginLeft: 65 }}>
        <div style={{ height: 400 }}>Nested fixture</div>
      </section>
      <div style={{ height: 400 }}>Outer space</div>
    </section>,
  );
  onTestFinished(installScrollbars(document));
  const outer = page.getByRole('region', { name: 'Outer scroller' });
  const inner = page.getByRole('region', { name: 'Inner scroller' });
  await expect.element(inner).toBeVisible();
  const child = inner.element().firstElementChild!;
  moveTo(child, 96, 30);
  await expect.element(inner).toHaveAttribute('data-scroll-y');
  await expect.element(outer).not.toHaveAttribute('data-scroll-y');
});

it('keeps the first visible message in place when an older history page is prepended', async () => {
  const rows = (prefix: string, count: number): Message[] =>
    Array.from({ length: count }, (_, i) => ({
      id: prefix + i,
      role: 'user',
      text: prefix + i,
    }));
  const load = vi.fn();
  function Fixture() {
    const [messages, setMessages] = useState(rows('recent-', 20));
    const [next, setNext] = useState<string | null>('fixture-cursor');
    const [chat] = useState(() => ({
      ...initialChat(
        {
          id: 'history-fixture',
          title: 'Fixture',
          cwd: '/project',
          created_at: 1,
          updated_at: 1,
          archived: false,
          state: 'idle',
        },
        'fixture',
        {
          mode: 'agent',
          model: 'fixture',
          effort: null,
          full_access: false,
          approval_policy: 'on-request',
          reviewer: 'user',
        },
        [],
      ),
      scroll: 160,
    }));
    const scroll = useConversationScroll(
      { ...chat, messages, nextCursor: next },
      ignoreScrollUpdate,
      async () => {
        load();
        setMessages((previous) => [...rows('older-', 4), ...previous]);
        setNext(null);
      },
      vi.fn(),
    );
    return (
      <section
        aria-label="History scroller"
        ref={scroll.scroll}
        onScroll={scroll.onScroll}
        style={{ width: 300, height: 100, overflow: 'auto', overflowAnchor: 'none' }}
      >
        <div ref={scroll.messages}>
          {messages.map((message) => (
            <div key={message.id} data-message-id={message.id} style={{ height: 25 }}>
              {message.text}
            </div>
          ))}
        </div>
      </section>
    );
  }
  render(<Fixture />);
  const scroller = page.getByRole('region', { name: 'History scroller' });
  await expect.element(scroller).toBeVisible();
  const element = scroller.element();
  await expect.poll(() => element.scrollTop).toBe(160);
  const anchor = () =>
    element.querySelector('[data-message-id="recent-1"]')!.getBoundingClientRect().top -
    element.getBoundingClientRect().top;
  element.scrollTop = 35;
  const before = anchor();
  await expect.element(scroller.getByText('older-0', { exact: true })).toBeInTheDocument();
  await expect.poll(() => anchor()).toBe(before);
  expect(load).toHaveBeenCalledOnce();
});

it.each(['monaco', 'xterm'] as const)(
  'keeps the %s scrollbar revealed until the pointer releases the drag',
  async (engine) => {
    const viewportClass = engine === 'monaco' ? 'monaco-scrollable-element' : 'xterm-scrollable-element';
    render(
      <section aria-label="Fixture renderer" className={engine === 'xterm' ? 'xterm' : undefined}>
        <div role="region" aria-label="Fixture viewport" className={viewportClass} style={{ width: 160, height: 100 }}>
          <div className="scrollbar vertical" style={{ width: 7, height: 100 }}>
            <div className="slider" style={{ width: 7, height: 30 }} />
          </div>
        </div>
      </section>,
    );
    onTestFinished(installScrollbars(document));
    const renderer = page.getByRole('region', { name: 'Fixture renderer' });
    const viewport = renderer.getByRole('region', { name: 'Fixture viewport' });
    await expect.element(viewport).toBeVisible();
    const target = engine === 'xterm' ? renderer.element() : viewport.element();
    const bounds = viewport.element().getBoundingClientRect();
    const pointer = (type: string, distance: number) =>
      target.dispatchEvent(
        new PointerEvent(type, {
          bubbles: true,
          pointerType: 'mouse',
          button: 0,
          clientX: bounds.right - distance,
          clientY: bounds.top + 20,
        }),
      );
    pointer('pointerdown', 3);
    await expect.element(viewport).toHaveAttribute('data-scroll-y');
    pointer('pointermove', 40);
    // The ordinary fade would finish during this interval if the drag were not holding visibility.
    await new Promise((resolve) => setTimeout(resolve, 900));
    await expect.element(viewport).toHaveAttribute('data-scroll-y');
    pointer('pointerup', 40);
    await expect.element(viewport).not.toHaveAttribute('data-scroll-y');
  },
);
