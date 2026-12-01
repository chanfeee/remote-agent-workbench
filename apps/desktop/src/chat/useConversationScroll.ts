import { useCallback, useLayoutEffect, useRef } from 'react';
import type { ChatState, ChatUpdate } from './state';

const INITIAL_PREFETCH_PAGES = 3;
const SCROLL_PREFETCH_PAGES = 2;
const BOTTOM_THRESHOLD = 2;
const MESSAGE_SELECTOR = '[data-message-id]';

/** Owns following, reading position and bounded history prefetch for one view. */
export function useConversationScroll(
  chat: ChatState | undefined,
  update: ChatUpdate,
  load: (active?: () => boolean) => Promise<void>,
  report: (error: unknown) => void,
) {
  const scroll = useRef<HTMLDivElement>(null);
  const messages = useRef<HTMLDivElement>(null);
  const following = useRef(true);
  const previousTop = useRef(0);
  const frame = useRef<number | null>(null);
  const remaining = useRef(0);
  const pending = useRef(false);
  const lifetime = useRef({ active: false });
  const anchor = useRef<{ id: string; contentTop: number } | null>(null);
  const visibleItems = useRef(new Set<HTMLElement>());
  const rememberPending = useRef(false);
  const latest = useRef({ chat, load, report });
  latest.current = { chat, load, report };

  const remember = useCallback(() => {
    rememberPending.current = false;
    const view = scroll.current;
    anchor.current = null;
    if (!view || following.current) return;
    const { top, bottom } = view.getBoundingClientRect();
    const scrollTop = view.scrollTop;
    let first: { id: string; contentTop: number } | null = null;
    for (const item of visibleItems.current) {
      if (!view.contains(item) || item.dataset.messageId === undefined) continue;
      const bounds = item.getBoundingClientRect();
      if (bounds.bottom <= top || bounds.top >= bottom) continue;
      const contentTop = bounds.top - top + scrollTop;
      if (!first || contentTop < first.contentTop) first = { id: item.dataset.messageId, contentTop };
    }
    if (first) {
      anchor.current = first;
      return;
    }
    // Observer entries can be unavailable initially or stale after a scroll jump.
    for (const item of view.querySelectorAll<HTMLElement>(MESSAGE_SELECTOR)) {
      const bounds = item.getBoundingClientRect();
      if (bounds.bottom > top) {
        anchor.current = { id: item.dataset.messageId!, contentTop: bounds.top - top + scrollTop };
        break;
      }
    }
  }, []);
  const trackScroll = useCallback(() => {
    const view = scroll.current;
    if (!view) return false;
    const movement = view.scrollTop - previousTop.current;
    const distance = view.scrollHeight - view.clientHeight - view.scrollTop;
    if (movement < 0 && distance > BOTTOM_THRESHOLD) following.current = false;
    else if (movement > 0 && Math.abs(distance) <= BOTTOM_THRESHOLD) following.current = true;
    previousTop.current = view.scrollTop;
    return movement !== 0;
  }, []);
  // Correct layout before paint so history never flashes at the previous offset.
  const syncPosition = useCallback(() => {
    const view = scroll.current;
    if (!view || !view.clientHeight) return;
    // Native scrolling can precede its scroll event. Observe it before correcting layout.
    trackScroll();
    const saved = anchor.current;
    let clamped = false;
    if (following.current) {
      if (view.scrollHeight - view.clientHeight - view.scrollTop > BOTTOM_THRESHOLD) {
        // Let the browser clamp to the exact bottom, including fractional pixels.
        view.scrollTop = view.scrollHeight;
        previousTop.current = view.scrollTop;
      }
    } else if (saved && !latest.current.chat?.edit) {
      const item = view.querySelector<HTMLElement>(`[data-message-id="${CSS.escape(saved.id)}"]`);
      if (item) {
        // Content coordinates exclude the user's own movement between scroll events.
        const contentTop = item.getBoundingClientRect().top - view.getBoundingClientRect().top + view.scrollTop;
        const before = view.scrollTop;
        const top = before + contentTop - saved.contentTop;
        const bounded = Math.max(0, Math.min(top, view.scrollHeight - view.clientHeight));
        if (Math.abs(bounded - before) > 1) {
          view.scrollTop = bounded;
          previousTop.current = view.scrollTop;
        }
        // Keep the anchor if a disappearing retry row temporarily requires a
        // negative offset; the incoming page will provide room to restore it.
        clamped = Math.abs(view.scrollTop - top) > 1;
        saved.contentTop += view.scrollTop - before;
      }
    }
    if (!clamped) remember();
    else rememberPending.current = false;
  }, [remember, trackScroll]);
  const schedule = useCallback(
    function schedule() {
      if (frame.current !== null || !lifetime.current.active) return;
      frame.current = requestAnimationFrame(() => {
        frame.current = null;
        const view = scroll.current;
        const { chat, load, report } = latest.current;
        if (!view || !view.clientHeight) return;
        if (rememberPending.current) remember();
        if (
          !chat?.historyReady ||
          !chat.nextCursor ||
          chat.historyLoading ||
          chat.historyError ||
          chat.edit ||
          chat.closed ||
          pending.current
        )
          return;
        if (!remaining.current && view.scrollTop < view.clientHeight) remaining.current = SCROLL_PREFETCH_PAGES;
        if (!remaining.current) return;
        remaining.current--;
        pending.current = true;
        const current = lifetime.current;
        void load(() => current.active)
          .catch((error) => {
            if (current.active) report(error);
          })
          .finally(() => {
            pending.current = false;
            schedule();
          });
      });
    },
    [remember],
  );
  useLayoutEffect(() => {
    const current = { active: true };
    lifetime.current = current;
    return () => {
      current.active = false;
    };
  }, [chat?.session.id, !!chat?.edit, chat?.closed]);
  useLayoutEffect(() => {
    const view = scroll.current;
    if (!view) return;
    const saved = latest.current.chat?.scroll;
    remaining.current = saved == null ? INITIAL_PREFETCH_PAGES : 0;
    view.scrollTop = saved ?? view.scrollHeight;
    previousTop.current = view.scrollTop;
    following.current = view.scrollHeight - view.scrollTop - view.clientHeight <= BOTTOM_THRESHOLD;
    const visible = visibleItems.current;
    let mutations: MutationObserver | undefined;
    let intersection: IntersectionObserver | undefined;
    if (typeof IntersectionObserver !== 'undefined') {
      const observer = new IntersectionObserver(
        (entries) => {
          for (const entry of entries) {
            const target = entry.target as HTMLElement;
            if (entry.isIntersecting && view.contains(target) && target.matches(MESSAGE_SELECTOR)) visible.add(target);
            else visible.delete(target);
          }
        },
        { root: view },
      );
      intersection = observer;
      const register = (item: HTMLElement) => {
        if (view.contains(item) && item.matches(MESSAGE_SELECTOR)) observer.observe(item);
        else {
          observer.unobserve(item);
          visible.delete(item);
        }
      };
      const registerTree = (node: Node) => {
        if (!(node instanceof HTMLElement)) return;
        if (node.matches(MESSAGE_SELECTOR)) register(node);
        node.querySelectorAll<HTMLElement>(MESSAGE_SELECTOR).forEach(register);
      };
      registerTree(view);
      mutations = new MutationObserver((records) => {
        for (const record of records) {
          if (record.type === 'attributes') register(record.target as HTMLElement);
          record.removedNodes.forEach(registerTree);
          record.addedNodes.forEach(registerTree);
        }
      });
      mutations.observe(view, { subtree: true, childList: true, attributeFilter: ['data-message-id'] });
    }
    remember();
    const observer = new ResizeObserver(() => {
      syncPosition();
      schedule();
    });
    observer.observe(view);
    if (messages.current) observer.observe(messages.current);
    schedule();
    return () => {
      observer.disconnect();
      mutations?.disconnect();
      intersection?.disconnect();
      visible.clear();
      rememberPending.current = false;
      if (frame.current !== null) cancelAnimationFrame(frame.current);
      frame.current = null;
      update({ scroll: view.scrollTop });
    };
  }, [chat?.session.id, update, remember, schedule, syncPosition]);
  useLayoutEffect(() => {
    syncPosition();
    schedule();
  }, [
    chat?.messages,
    chat?.turns,
    chat?.questions,
    chat?.historyReady,
    chat?.historyLoading,
    chat?.historyError,
    chat?.nextCursor,
    !!chat?.edit,
    chat?.closed,
    schedule,
    syncPosition,
  ]);
  const onScroll = useCallback(() => {
    if (trackScroll()) rememberPending.current = true;
    schedule();
  }, [trackScroll, schedule]);
  const pauseFollow = useCallback(() => {
    following.current = false;
    remember();
  }, [remember]);
  const followLatest = useCallback(() => {
    following.current = true;
    if (scroll.current) previousTop.current = scroll.current.scrollTop;
    anchor.current = null;
    syncPosition();
    schedule();
  }, [schedule, syncPosition]);
  return { scroll, messages, onScroll, pauseFollow, followLatest };
}
