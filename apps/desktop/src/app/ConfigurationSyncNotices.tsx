import { Cable, Info, X } from 'lucide-react';
import type { Server } from '../bridge/types';
import { translate, useI18n } from '../i18n';
import { IconButton } from '../ui/controls';
import styles from './App.module.css';
import type { ConfigurationNotice } from './useApplication';

export function ConfigurationSyncNotices({
  servers,
  config,
}: {
  servers: Server[];
  config: {
    notices: Record<string, ConfigurationNotice>;
    dismiss: (serverId: string) => void;
  };
}) {
  const { t, locale } = useI18n();
  return Object.values(config.notices)
    .filter((notice) => !notice.dismissed)
    .map((notice) => {
      const failed = notice.status === 'conflict' || notice.status === 'failed' || notice.status === 'unconfirmed';
      const server = servers.find((server) => server.id === notice.server_id)?.name ?? notice.server;
      return (
        <div key={notice.server_id} className={styles.banner} role={failed ? 'alert' : 'status'} aria-label={server}>
          {failed ? <Cable size={16} /> : <Info size={16} />}
          <span>
            <strong>{server}</strong> {translate(locale, notice.message)}
            {notice.status === 'conflict' && <> {t('Revision {revision}', { revision: notice.revision })}</>}
          </span>
          <IconButton label={t('Dismiss notice')} onClick={() => config.dismiss(notice.server_id)}>
            <X size={14} />
          </IconButton>
        </div>
      );
    });
}
