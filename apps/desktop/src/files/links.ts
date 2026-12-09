import { relativePath } from './context';

const lineReference = /:[1-9]\d*(?::[1-9]\d*)?(?:-[1-9]\d*(?::[1-9]\d*)?)?$/;

export function conversationLinkHref(href: string): string {
  // `main.rs:12` resembles a URI scheme to the browser. Spell it as a relative path.
  const path = href.split(/[?#]/, 1)[0];
  return /^[a-z][a-z\d+.-]*\.[a-z\d+.-]+:/i.test(path) && lineReference.test(path) ? `./${href}` : href;
}

const localTauri = /^(?:tauri:\/\/localhost|https?:\/\/tauri\.localhost)(?=\/|[?#]|$)/i;
const invalidPath = /[\x00-\x1f\x7f\\]/;

function linkProtocol(href: string): 'web' | 'file' | 'unsupported' {
  if (!href || invalidPath.test(href) || href.includes(' ') || href.startsWith('#') || href.startsWith('//'))
    return 'unsupported';
  if (localTauri.test(href)) return 'file';
  if (/^https?:\/\//i.test(href)) return 'web';
  return /^[a-z][a-z\d+.-]*:/i.test(href) ? 'unsupported' : 'file';
}

export function linkKind(href: string): 'web' | 'file' | 'unsupported' {
  const kind = linkProtocol(href);
  try {
    if (kind === 'file') decodeFilePath(href, false);
    if (kind === 'web' && invalidPath.test(decodeURIComponent(href))) return 'unsupported';
    return kind;
  } catch {
    return 'unsupported';
  }
}

export interface RemoteFileTarget {
  root: string;
  path: string;
  external: boolean;
}

export function workspaceFilePath(href: string, workspace: string, base = workspace): string {
  const target = remoteFileTarget(href, workspace, base);
  if (target.external) throw new Error('This file is outside the current workspace.');
  return target.path;
}

export function conversationFileTarget(href: string, workspace: string): RemoteFileTarget {
  return resolveFileTarget(conversationLinkHref(href), workspace, workspace, true);
}

export function remoteFileTarget(href: string, root: string, base = root): RemoteFileTarget {
  return resolveFileTarget(href, root, base, false);
}

export function fileLinkPath(href: string, hasLineReference = false): string {
  if (linkProtocol(href) !== 'file') throw new Error('This is not a supported remote file link.');
  return decodeFilePath(href, hasLineReference);
}

export class DirectoryLinkError extends Error {}

function decodeFilePath(href: string, hasLineReference: boolean): string {
  const head = href.split(/[?#]/, 1)[0];
  const encoded = localTauri.test(head) ? head.replace(localTauri, '') || '/' : head;
  let path: string;
  let suffix: string;
  try {
    // Encoded colons belong to the file name. Strip the source location before decoding it.
    const stripped = hasLineReference ? encoded.replace(lineReference, '') : encoded;
    path = decodeURIComponent(stripped || encoded);
    suffix = decodeURIComponent(href.slice(head.length));
  } catch {
    throw new Error('The file link contains invalid URL encoding.');
  }
  if (!path || invalidPath.test(path) || invalidPath.test(suffix) || path.startsWith('//'))
    throw new Error('The file link contains an invalid path.');
  return path;
}

function resolveFileTarget(href: string, root: string, base: string, hasLineReference: boolean): RemoteFileTarget {
  const path = fileLinkPath(href, hasLineReference);
  const parts: string[] = [];
  for (const part of (path.startsWith('/') ? path : `${base}/${path}`).split('/')) {
    if (!part || part === '.') continue;
    if (part === '..') parts.pop();
    else parts.push(part);
  }
  const relative = relativePath(root, `/${parts.join('/')}`);
  if (!parts.length) throw new DirectoryLinkError('This link points to a directory, not a file.');
  if (relative === '') throw new DirectoryLinkError('This link points to the workspace directory, not a file.');
  if (/(?:^|\/)\.{1,2}$|\/$/.test(path)) throw new DirectoryLinkError('This link points to a directory, not a file.');
  if (relative !== undefined) return { root, path: relative, external: false };
  const name = parts.pop()!;
  return { root: `/${parts.join('/')}`, path: name, external: true };
}
