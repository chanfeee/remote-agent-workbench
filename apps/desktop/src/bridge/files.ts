export interface WorkspaceTarget {
  server: string;
  path: string;
}
export interface CurrentWorkspace extends WorkspaceTarget {
  id: string;
  hostname?: string;
}
export interface FileContext extends CurrentWorkspace {
  kind: 'server' | 'workspace';
}
export type Choice = 'replace' | 'keep_both' | 'skip' | 'merge';
export interface Transfer {
  id: string;
  name: string;
  server: string;
  workspace: string;
  direction: 'upload' | 'download';
  destination: string;
  status: 'queued' | 'paused' | 'preparing' | 'running' | 'reconnecting' | 'conflict' | 'completed' | 'cancelled';
  bytes: number;
  total: number;
  files: number;
  completed: number;
  skipped: number;
  message: string | null;
  error_code: string | null;
  conflict: { path: string; source: string; destination: string } | null;
  active: boolean;
  owned: boolean;
}
export interface Granted {
  token: string;
  names: string[];
}

export interface SkippedTransfers {
  paths: string[];
  next: number | null;
}

export interface FileTailChunk {
  path: string;
  text: string;
  start_offset: number;
  end_offset: number;
  total_bytes: number;
  truncated_head: boolean;
  revision: string;
}
export type AttachmentInput = { kind: 'image'; name: string; bytes: number[] } | { kind: 'drop'; token: string };

export interface FileSearchPage {
  paths: string[];
  next_cursor: string | null;
  truncated: boolean;
}
export interface TextMatch {
  path: string;
  line: number;
  column: number;
  text: string;
}
export interface TextSearchPage {
  matches: TextMatch[];
  next_cursor: string | null;
  truncated: boolean;
}
export interface GitStatusEntry {
  path: string;
  status: string;
  staged: boolean;
  unstaged: boolean;
}
export interface GitStatusReport {
  available: boolean;
  branch: string | null;
  entries: GitStatusEntry[];
  truncated: boolean;
}
export interface GitDiffPage {
  diff: string;
  next_cursor: number | null;
  truncated: boolean;
}
export interface GitWorktreeResult {
  path: string;
  source_path?: string | null;
  head_commit?: string | null;
}
