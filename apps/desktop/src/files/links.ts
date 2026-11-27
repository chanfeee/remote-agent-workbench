import { relativePath } from './context';

const lineReference = /:[1-9]\d*(?::[1-9]\d*)?(?:-[1-9]\d*(?::[1-9]\d*)?)?$/;

export function conversationLinkHref(href: string): string {
  // `main.rs:12` resembles a URI scheme to the browser. Spell it as a relative path.
  const path = href.split(/[?#]/, 1)[0];
  return /^[a-z][a-z\d+.-]*\.[a-z\d+.-]+:/i.test(path) && lineReference.test(path) ? `./${href}` : href;
}

export function linkKind(href: string): 'web' | 'file' | 'unsupported' {
  if (!href || /[\x00-\x20\\]/.test(href) || href.startsWith('#') || href.startsWith('//')) return 'unsupported';
  if (/^https?:\/\//i.test(href)) return 'web';
  if (/^tauri:/i.test(href)) {
    try {
      const url = new URL(href);
      return url.hostname === 'localhost' && !url.username && !url.password && !url.port ? 'file' : 'unsupported';
    } catch {
      return 'unsupported';
    }
  }
  return /^[a-z][a-z\d+.-]*:/i.test(href) ? 'unsupported' : 'file';
}

// Resolve only within the conversation's remote workspace, never the WebView's
// origin or this computer's filesystem. Decode once before checking traversal.
export function workspaceFilePath(href: string, workspace: string, base = workspace): string {
  return resolveFilePath(href, workspace, base, false);
}

export function conversationFilePath(href: string, workspace: string): string {
  return resolveFilePath(conversationLinkHref(href), workspace, workspace, true);
}

function resolveFilePath(href: string, workspace: string, base: string, hasLineReference: boolean): string {
  if (linkKind(href) !== 'file') throw new Error('This is not a supported remote file link.');
  const encoded = /^tauri:/i.test(href) ? new URL(href).pathname : href.split(/[?#]/, 1)[0];
  let path: string;
  try {
    // Encoded colons belong to the file name. Strip the source location before decoding it.
    path = decodeURIComponent(hasLineReference ? encoded.replace(lineReference, '') : encoded);
  } catch {
    throw new Error('The file link contains invalid URL encoding.');
  }
  if (!path || /[\x00-\x1f\x7f\\]/.test(path)) throw new Error('The file link contains an invalid path.');
  const parts: string[] = [];
  for (const part of (path.startsWith('/') ? path : `${base}/${path}`).split('/')) {
    if (!part || part === '.') continue;
    if (part === '..') parts.pop();
    else parts.push(part);
  }
  const relative = relativePath(workspace, `/${parts.join('/')}`);
  if (relative === undefined) throw new Error('This file is outside the current conversation workspace.');
  if (!relative) throw new Error('This link points to the workspace directory, not a file.');
  return relative;
}
