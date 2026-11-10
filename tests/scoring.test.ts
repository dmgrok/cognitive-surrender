import { describe, it, expect } from 'vitest';
import { computeComplexity, getThresholdMs, classifyVerdict, calculateCSI, csiLabel, summarize, countable } from '../src/scoring.js';
import { getProvocation } from '../src/provocations.js';
import type { Decision, Verdict } from '../src/storage.js';

function d(verdict: Verdict, extra: Partial<Decision> = {}): Decision {
  return {
    v: 2, ts: Date.now(), sid: 's1', tool: 'Bash', mode: 'default', verdict, cause: null,
    time_ms: verdict === 'reviewed' ? 8000 : verdict === 'rubber_stamped' ? 500 : null,
    complexity: 0.7, threshold_ms: 4500, len: 10, ...extra,
  };
}

describe('computeComplexity', () => {
  it('assigns high weight to Bash', () => {
    expect(computeComplexity('Bash', 'ls')).toBeCloseTo(0.85, 1);
  });

  it('scales up for long inputs', () => {
    const short = computeComplexity('Bash', 'ls');
    const long = computeComplexity('Bash', 'x'.repeat(600));
    expect(long).toBeGreaterThan(short);
  });

  it('caps at 1.0', () => {
    const score = computeComplexity('Bash', 'function foo() { class Bar { import x } const y = 1; }'.repeat(100));
    expect(score).toBeLessThanOrEqual(1.0);
  });

  it('assigns low weight to Read', () => {
    expect(computeComplexity('Read', '/some/file')).toBeLessThan(0.3);
  });
});

describe('getThresholdMs', () => {
  it('returns at least 1000ms for zero complexity', () => {
    expect(getThresholdMs(0)).toBe(1000);
  });

  it('returns at most 6000ms for full complexity', () => {
    expect(getThresholdMs(1.0)).toBe(6000);
  });
});

describe('classifyVerdict', () => {
  it('returns bypassed for null decision time', () => {
    expect(classifyVerdict(null, 0.5)).toBe('bypassed');
  });

  it('returns rubber_stamped when under threshold', () => {
    const complexity = 0.5;
    const threshold = getThresholdMs(complexity);
    expect(classifyVerdict(threshold - 1, complexity)).toBe('rubber_stamped');
  });

  it('returns reviewed when at or above threshold', () => {
    const complexity = 0.5;
    const threshold = getThresholdMs(complexity);
    expect(classifyVerdict(threshold, complexity)).toBe('reviewed');
  });
});

describe('calculateCSI', () => {
  it('returns 0 for empty decisions', () => {
    expect(calculateCSI([])).toBe(0);
  });

  it('ignores calls you were never asked about', () => {
    expect(calculateCSI([d('bypassed', { cause: 'auto_mode' }), d('auto_denied'), d('answered')])).toBe(0);
  });

  it('returns 100 for all rubber_stamped decisions', () => {
    expect(calculateCSI(Array.from({ length: 5 }, () => d('rubber_stamped')))).toBe(100);
  });

  it('returns 0 for all reviewed decisions', () => {
    expect(calculateCSI(Array.from({ length: 5 }, () => d('reviewed')))).toBe(0);
  });

  it('counts a denial as an engaged decision', () => {
    expect(calculateCSI([d('rubber_stamped'), d('denied')])).toBe(50);
  });

  it('does not depend on when the week is read (no recency weighting)', () => {
    const old = [d('rubber_stamped', { ts: Date.now() - 6 * 864e5 }), d('reviewed')];
    expect(calculateCSI(old)).toBe(50);
  });
});

describe('summarize', () => {
  const week = [
    d('reviewed'), d('rubber_stamped'), d('rubber_stamped'), d('denied'),
    d('bypassed', { cause: 'auto_mode' }), d('auto_denied'),
    d('bypassed', { cause: 'read_only', tool: 'Read' }), d('answered', { tool: 'AskUserQuestion' }),
  ];

  it('separates prompted decisions, delegation, read-only and questions', () => {
    const s = summarize(week);
    expect(s).toMatchObject({
      calls: 6, prompted: 4, reviewed: 1, rubberStamped: 2, denied: 1,
      delegated: 2, autoDenied: 1, readOnly: 1, answered: 1,
      rubberStampRate: 50, delegationShare: 33,
    });
  });

  it('countable drops read-only tools and answered questions', () => {
    expect(countable(week)).toHaveLength(6);
  });
});

describe('getProvocation', () => {
  it('names the tool and time of the fastest stamp but never any command text', () => {
    const text = getProvocation({
      csi: 80, totalDecisions: 3, rubberStampedCount: 2, bypassedCount: 0, reviewedCount: 1,
      fastestRubberStamp: { tool: 'Bash', ms: 400 }, worstTool: 'Bash', avgDecisionTime: 1000,
    });
    expect(text).toContain('Bash call in 0.4s');
    expect(text).not.toContain('→');
  });
});

describe('csiLabel', () => {
  it('returns a string for any score', () => {
    for (const n of [0, 25, 50, 75, 100]) {
      expect(typeof csiLabel(n)).toBe('string');
    }
  });
});
