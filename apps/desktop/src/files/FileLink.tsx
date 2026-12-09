import type { ReactNode } from 'react';
import { useI18n } from '../i18n';
import type { MenuItem } from '../ui/controls';
import { RowMenu } from '../ui/RowMenu';

export function FileLink({
  href,
  path,
  children,
  onOpen,
  report,
}: {
  href: string;
  path: string;
  children: ReactNode;
  onOpen?: () => Promise<void>;
  report: (error: unknown) => void;
}) {
  const { t } = useI18n();
  const open = onOpen ? () => void onOpen().catch(report) : undefined;
  const items: MenuItem[] = [];
  if (open) items.push({ label: t('Open file'), action: open });
  items.push({ label: t('Copy path'), action: () => void navigator.clipboard.writeText(path).catch(report) });
  return (
    <RowMenu inline items={items}>
      <a
        href={href}
        title={path}
        onClick={(event) => {
          event.preventDefault();
          if (open) open();
          else report(new Error('Open this conversation in its workspace to view the file.'));
        }}
      >
        {children}
      </a>
    </RowMenu>
  );
}
