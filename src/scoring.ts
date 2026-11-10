import type { Decision, Verdict } from './storage.js';

const TOOL_WEIGHTS: Record<string, number> = {
  Bash: 0.85,
  PowerShell: 0.85,
  Write: 0.75,
  Edit: 0.65,
  NotebookEdit: 0.65,
  MultiEdit: 0.70,
  WebFetch: 0.25,
  WebSearch: 0.15,
  Read: 0.10,
  Glob: 0.05,
  Grep: 0.05,
  LS: 0.05,
};

const CODE_KEYWORDS = /\b(function|class|import|export|const |let |def |async |await )\b/;

export function computeComplexity(toolName: string, inputStr: string): number {
  let score = TOOL_WEIGHTS[toolName] ?? 0.30;
  if (inputStr.length > 500) score += 0.10;
  if (inputStr.length > 2000) score += 0.10;
  if (CODE_KEYWORDS.test(inputStr)) score += 0.05;
  return Math.min(score, 1.0);
}

export function getThresholdMs(complexity: number): number {
  return Math.round(1000 + complexity * 5000);
}

export function classifyVerdict(decisionTimeMs: number | null, complexity: number): Verdict {
  if (decisionTimeMs === null) return 'bypassed';
  const threshold = getThresholdMs(complexity);
  return decisionTimeMs >= threshold ? 'reviewed' : 'rubber_stamped';
}

/** A human saw a permission prompt and decided. */
export function isPrompted(d: Decision): boolean {
  return d.verdict === 'reviewed' || d.verdict === 'rubber_stamped' || d.verdict === 'denied';
}

/** Ran (or was refused) without asking you: settings, mode or the auto-mode classifier decided. */
export function isDelegated(d: Decision): boolean {
  return (d.verdict === 'bypassed' && d.cause !== 'read_only') || d.verdict === 'auto_denied';
}

/** Tool calls that count at all: drops answered questions and read-only tools that never prompt. */
export function countable(decisions: Decision[]): Decision[] {
  return decisions.filter(d => d.verdict !== 'answered' && !(d.verdict === 'bypassed' && d.cause === 'read_only'));
}

export interface Summary {
  calls: number;          // countable tool calls
  prompted: number;       // reviewed + rubber_stamped + denied
  reviewed: number;
  rubberStamped: number;
  denied: number;
  delegated: number;      // bypassed (not read-only) + auto_denied
  autoDenied: number;
  readOnly: number;
  answered: number;
  rubberStampRate: number; // rubber_stamped / prompted, 0–100
  delegationShare: number; // delegated / calls, 0–100
}

export function summarize(decisions: Decision[]): Summary {
  const count = (f: (d: Decision) => boolean) => decisions.filter(f).length;
  const reviewed = count(d => d.verdict === 'reviewed');
  const rubberStamped = count(d => d.verdict === 'rubber_stamped');
  const denied = count(d => d.verdict === 'denied');
  const autoDenied = count(d => d.verdict === 'auto_denied');
  const delegated = count(isDelegated);
  const readOnly = count(d => d.verdict === 'bypassed' && d.cause === 'read_only');
  const answered = count(d => d.verdict === 'answered');
  const prompted = reviewed + rubberStamped + denied;
  const calls = prompted + delegated;
  return {
    calls, prompted, reviewed, rubberStamped, denied, delegated, autoDenied, readOnly, answered,
    rubberStampRate: prompted > 0 ? Math.round((rubberStamped / prompted) * 100) : 0,
    delegationShare: calls > 0 ? Math.round((delegated / calls) * 100) : 0,
  };
}

/**
 * Cognitive Surrender Index (0–100): complexity-weighted share of prompted decisions
 * that were rubber-stamped. Denials count as engaged decisions. Calls you were never
 * asked about are reported separately as the delegation share.
 */
export function calculateCSI(decisions: Decision[]): number {
  let weightedRubberStamps = 0;
  let totalWeight = 0;

  for (const d of decisions) {
    if (!isPrompted(d)) continue;
    const weight = 0.5 + d.complexity;
    totalWeight += weight;
    if (d.verdict === 'rubber_stamped') weightedRubberStamps += weight;
  }

  if (totalWeight === 0) return 0;
  return Math.round((weightedRubberStamps / totalWeight) * 100);
}

export function csiLabel(csi: number): string {
  if (csi >= 90) return 'AUTOPILOT ENGAGED';
  if (csi >= 75) return 'basically a rubber stamp with legs';
  if (csi >= 60) return 'trust issues... in the wrong direction';
  if (csi >= 45) return 'questionable oversight';
  if (csi >= 30) return 'cautiously curious';
  if (csi >= 15) return 'genuinely reviewing';
  return 'trust issues (good ones)';
}
