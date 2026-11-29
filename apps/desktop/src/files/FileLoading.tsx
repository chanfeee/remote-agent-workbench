import { useI18n } from '../i18n';
export function FileTreeSkeleton({ depth = 0, path = '' }: { depth?: number; path?: string }) {
  const { t } = useI18n();
  return (
    <div
      className="file-tree-skeleton"
      role="status"
      aria-label={path ? t('Loading {path}', { path }) : t('Loading files')}
      aria-busy="true"
      style={{ paddingLeft: 30 + depth * 14 }}
    >
      {(depth ? [62, 78, 51] : [68, 83, 57, 76, 62, 88]).map((width, index) => (
        <div key={index} aria-hidden="true">
          <i />
          <span style={{ width: `${width}%` }} />
        </div>
      ))}
    </div>
  );
}

export function EditorSkeleton() {
  const { t } = useI18n();
  return (
    <div className="editor-skeleton" role="status" aria-label={t('Loading file content')} aria-busy="true">
      {[52, 71, 39, 64, 47, 76, 58, 33, 62, 44].map((width, index) => (
        <div key={index} aria-hidden="true">
          <i />
          <span style={{ width: `${width}%` }} />
        </div>
      ))}
    </div>
  );
}
