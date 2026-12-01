import { useEffect, useRef, useState } from 'react';
import { call } from '../bridge/client';
import type { useChats } from './useChats';

type Controller = Pick<ReturnType<typeof useChats>, 'store' | 'register' | 'update' | 'action' | 'close'>;

export function useSideChat(parent: string | null, chats: Controller, report: (error: unknown) => void) {
  const [side, setSide] = useState<{ parent: string; id: string } | null>(null);
  const liveId = useRef<string | null>(null);
  const epoch = useRef(0);
  const controller = useRef(chats);
  controller.current = chats;
  async function release(id: string) {
    await controller.current.close(id);
    controller.current.store.forget(id);
  }
  useEffect(() => {
    return () => {
      epoch.current++;
      const id = liveId.current;
      liveId.current = null;
      if (id) void release(id).catch(report);
    };
  }, [parent, report]);
  return {
    id: side?.parent === parent && side?.id === liveId.current ? liveId.current : null,
    async open(server: string, prompt: string) {
      if (!parent || liveId.current) return;
      const current = ++epoch.current;
      const opened = await call('session_side', { id: parent });
      const id = opened.session.id;
      if (current !== epoch.current) {
        await call('session_close', { id });
        return;
      }
      try {
        chats.register(opened, server);
        chats.update(id, (chat) => ({ ...chat, historyReady: true, draft: prompt }));
        liveId.current = id;
        await call('session_stream_ready', {
          streamId: opened.stream_id,
          epoch: opened.epoch,
          checkpointSeq: opened.checkpoint_seq,
        });
        if (epoch.current === current) setSide({ parent, id });
      } catch (error) {
        liveId.current = null;
        await release(id);
        throw error;
      }
    },
    async close() {
      const id = liveId.current;
      if (!id) return;
      await release(id);
      liveId.current = null;
      setSide(null);
    },
  };
}
