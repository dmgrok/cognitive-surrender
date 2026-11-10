import { readdirSync, readFileSync, existsSync } from 'fs';
import { join } from 'path';
import { homedir } from 'os';

export const DATA_DIR = join(homedir(), '.cognitive-surrender');
export const DECISIONS_DIR = join(DATA_DIR, 'decisions');

/**
 * reviewed / rubber_stamped: you were prompted and approved (time_ms = prompt → approval).
 * denied: you were prompted and refused (no tool ran; time unknown).
 * bypassed: no prompt; `cause` says why (auto_mode, accept_edits, allow_rule, read_only, ...).
 * auto_denied: auto mode's classifier refused the call (PermissionDenied).
 * answered: you answered an AskUserQuestion; kept out of every rate.
 */
export type Verdict = 'reviewed' | 'rubber_stamped' | 'denied' | 'bypassed' | 'auto_denied' | 'answered';

export type BypassCause =
  | 'auto_mode' | 'accept_edits' | 'bypass_permissions' | 'plan_mode' | 'allow_rule' | 'read_only';

/** One line of ~/.cognitive-surrender/decisions/YYYY-MM-DD.jsonl. No command text, paths or user names. */
export interface Decision {
  v?: number;
  ts: number;
  sid: string;
  agent?: boolean;
  tool: string;
  mode?: string | null;
  verdict: Verdict;
  cause?: BypassCause | string | null;
  time_ms: number | null;
  complexity: number;
  threshold_ms: number;
  len: number;
}

export interface ReadOptions {
  days?: number;       // look back N days from today
  since?: number;      // epoch ms lower bound
  sessionId?: string;  // filter to one session
}

export function readDecisions(opts: ReadOptions = {}): Decision[] {
  if (!existsSync(DECISIONS_DIR)) return [];

  const files = readdirSync(DECISIONS_DIR)
    .filter(f => f.endsWith('.jsonl'))
    .sort(); // YYYY-MM-DD order

  // Compute date lower bound
  let sinceMs = opts.since ?? 0;
  if (opts.days !== undefined && opts.since === undefined) {
    sinceMs = Date.now() - opts.days * 24 * 60 * 60 * 1000;
  }

  const sinceDate = sinceMs > 0
    ? new Date(sinceMs).toISOString().slice(0, 10)
    : null;

  const results: Decision[] = [];

  for (const file of files) {
    const date = file.replace('.jsonl', '');
    if (sinceDate && date < sinceDate) continue;

    const path = join(DECISIONS_DIR, file);
    const content = readFileSync(path, 'utf8');

    for (const line of content.split('\n')) {
      if (!line.trim()) continue;
      try {
        const d = JSON.parse(line) as Decision;
        if (d.ts < sinceMs) continue;
        if (opts.sessionId && d.sid !== opts.sessionId) continue;
        results.push(d);
      } catch { /* skip malformed lines */ }
    }
  }

  return results;
}

export function readDecisionsAll(): Decision[] {
  return readDecisions({});
}
