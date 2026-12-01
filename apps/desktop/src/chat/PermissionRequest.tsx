import type { PermissionRequest } from '../bridge/types';
import { useI18n } from '../i18n';

const accessLabels = { read: 'Read', write: 'Write', deny: 'Deny', unrecognized: 'Unrecognized access' } as const;
const pathLabels = {
  path: 'Path',
  glob: 'Glob pattern',
  special: 'Special path',
  unrecognized: 'Unrecognized',
} as const;
const networkLabels = {
  absent: 'No network permission specified',
  unspecified: 'Network enabled state unspecified',
  unrecognized: 'Unrecognized network permission',
} as const;

export function PermissionRequestDetails({ request }: { request: PermissionRequest }) {
  const { t } = useI18n();
  const network = request.network;
  return (
    <dl className="permission-request-details">
      {request.reason && (
        <>
          <dt>{t('Reason')}</dt>
          <dd>{request.reason}</dd>
        </>
      )}
      <dt>{t('Working directory')}</dt>
      <dd>{request.cwd ? <code>{request.cwd}</code> : t('Unrecognized')}</dd>
      {request.environment && (
        <>
          <dt>{t('Execution environment')}</dt>
          <dd>
            <code>{request.environment}</code>
          </dd>
        </>
      )}
      <dt>{t('File access')}</dt>
      <dd>
        {request.filesystem.length ? (
          <ul>
            {request.filesystem.map(({ access, kind, target }, index) => (
              <li key={index}>
                {t(accessLabels[access])} · {t(pathLabels[kind])}
                {kind !== 'unrecognized' && <> · {target ? <code>{target}</code> : t('Unrecognized')}</>}
              </li>
            ))}
          </ul>
        ) : (
          t('No file access entries specified')
        )}
        {request.filesystem_omitted > 0 && (
          <div>{t('Additional file access entries omitted ({count})', { count: request.filesystem_omitted })}</div>
        )}
        {request.glob_scan_max_depth && (
          <div>{t('Glob scan depth limit ({count})', { count: request.glob_scan_max_depth })}</div>
        )}
      </dd>
      <dt>{t('Network')}</dt>
      <dd>
        {network === 'enabled' || network === 'disabled' ? (
          <code>enabled: {String(network === 'enabled')}</code>
        ) : (
          t(networkLabels[network])
        )}
        {request.network_scope_unrecognized && <div>{t('Unrecognized network scope details')}</div>}
      </dd>
      {request.unrecognized && (
        <>
          <dt>{t('Other details')}</dt>
          <dd>{t('Some permission details are unrecognized.')}</dd>
        </>
      )}
    </dl>
  );
}
