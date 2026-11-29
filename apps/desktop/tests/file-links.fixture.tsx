import { useEffect, useState } from 'react';
import { EditorArea } from '../src/app/ResourcePanels';
import styles from '../src/app/App.module.css';
import type { useApplication } from '../src/app/useApplication';
import { useNavigation } from '../src/app/useNavigation';
import { failure } from '../src/bridge/client';
import { SessionChat } from '../src/chat/SessionChat';
import { initialChat } from '../src/chat/state';
import { useChats } from '../src/chat/useChats';
import { useFiles } from '../src/files/useFiles';
import { useDialog } from '../src/ui/useDialog';

const cwd = '/home/fixture/project';
const sessions = [
  { id: 'alpha', server: 'alpha', cwd },
  { id: 'beta', server: 'beta', cwd },
  { id: 'sibling', server: 'alpha', cwd: '/home/fixture/sibling' },
];
const markdown = [
  '[Absolute](/home/fixture/project/decision.md)',
  '[Relative](./decision.md)',
  '[With line](tauri://localhost/home/fixture/project/decision.md:12:3)',
  '[Relative with line](decision.md:12)',
  '[Summary](tauri://localhost/home/fixture/project/program/5/result_A4/summary.md)',
  '[Encoded](tauri://localhost/home/fixture/project/%E4%B8%AD%E6%96%87%20file.md)',
  '[Outside](../private.md)',
  '[Outside with line](/home/fixture/private.md:9)',
  '[Root directory](/)',
  '[Workspace directory](.)',
  '[Local URL](file:///etc/passwd) · [Script URL](javascript:alert%281%29) · [Other Tauri](tauri://other/private.md)',
  '[Missing](missing.md)',
  '[Delayed](delayed.md)',
  '[Website](https://example.com/reference)',
].join('\n\n');

export function FileLinksFixture({
  app,
}: {
  app: Pick<
    ReturnType<typeof useApplication>,
    'catalog' | 'ready' | 'refresh' | 'preferences' | 'changePreferences' | 'dark'
  >;
}) {
  const [error, setError] = useState('');
  const report = (error: unknown) => setError(failure(error).message);
  const dialog = useDialog();
  const chats = useChats(report, dialog.ask);
  const files = useFiles();
  const nav = useNavigation({ ...app, report, setError, startupTarget: null }, chats, dialog, files);
  useEffect(() => {
    for (const { id, server, cwd } of sessions) {
      const session = { id, title: id, cwd, created_at: 1, updated_at: 1, archived: false, state: 'idle' };
      const chat = initialChat(
        session,
        server,
        {
          mode: 'agent',
          model: 'fixture',
          effort: 'medium',
          full_access: false,
          approval_policy: 'on-request',
          reviewer: 'user',
        },
        [],
      );
      chat.historyReady = true;
      chat.messages = [{ id: 'answer', role: 'assistant', text: markdown, complete: true }];
      chats.store.set(id, chat);
    }
  }, [chats.store]);
  return (
    <div style={{ flex: 1, minHeight: 0, display: 'flex', flexDirection: 'column' }}>
      <div>
        {sessions.map(({ id, server, cwd }) => (
          <button key={id} onClick={() => void nav.openSession(server, id, cwd).catch(report)}>
            Open {id}
          </button>
        ))}
        <output id="link-session">{nav.selected}</output>
        <output id="link-error">{error}</output>
      </div>
      <div className={styles.content}>
        <div className={styles.chatColumn}>
          <SessionChat
            id={nav.selected}
            controller={chats}
            onResume={() => {}}
            onFreshPlan={async () => {}}
            onDiff={() => {}}
            onOpenFile={nav.openSessionFile}
            report={report}
          />
        </div>
        <EditorArea
          app={{ ...app, report, setError }}
          nav={nav}
          files={files}
          fileActions={{
            save: async () => {},
            close: async (key) => {
              files.close(key);
              return true;
            },
          }}
        />
      </div>
    </div>
  );
}
