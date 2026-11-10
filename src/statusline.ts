// Status line: reads today's decision log (no shared cache file, so no write races).
// Claude Code pipes a JSON object with `session_id` on stdin.
import { existsSync, readFileSync } from 'fs';
import { join } from 'path';
import { homedir } from 'os';

const DECISIONS_DIR = join(homedir(), '.cognitive-surrender', 'decisions');

interface Row { ts: number; sid: string; verdict: string; cause?: string | null }

function readSince(sinceMs: number): Row[] {
  const out: Row[] = [];
  const days = [new Date(sinceMs), new Date()].map(d => d.toISOString().slice(0, 10));
  for (const day of [...new Set(days)]) {
    const p = join(DECISIONS_DIR, `${day}.jsonl`);
    if (!existsSync(p)) continue;
    for (const line of readFileSync(p, 'utf8').split('\n')) {
      if (!line.trim()) continue;
      try { const r = JSON.parse(line) as Row; if (r.ts >= sinceMs) out.push(r); } catch { /* skip */ }
    }
  }
  return out;
}

function summarize(rows: Row[]) {
  const n = (f: (r: Row) => boolean) => rows.filter(f).length;
  const reviewedOnly = n(r => r.verdict === 'reviewed');
  const denied = n(r => r.verdict === 'denied');
  const reviewed = reviewedOnly + denied;
  const stamped = n(r => r.verdict === 'rubber_stamped');
  const auto = n(r => (r.verdict === 'bypassed' && r.cause !== 'read_only') || r.verdict === 'auto_denied');
  const prompted = reviewed + stamped;
  const total = prompted + auto;
  // surrender = calls you didn't engage with: rubber-stamped + never asked (read-only tools excluded)
  const surrenderPct = total > 0 ? Math.round(((stamped + auto) / total) * 100) : 0;
  return { reviewedOnly, denied, stamped, auto, total, surrenderPct };
}

const dot = (pct: number) => (pct < 30 ? '●' : pct < 60 ? '◐' : '○');

let raw = '';
process.stdin.on('data', c => { raw += c; });
process.stdin.on('end', () => {
  let sid: string | null = null;
  try { sid = JSON.parse(raw).session_id ?? null; } catch { /* no session info */ }
  const midnight = new Date(); midnight.setHours(0, 0, 0, 0);
  const rows = readSince(midnight.getTime());
  const day = summarize(rows);
  if (day.total === 0) { process.stdout.write('cs: no activity today\n'); return; }
  const fmt = (s: ReturnType<typeof summarize>) =>
    `${s.reviewedOnly} reviewed · ${s.denied} denied · ${s.stamped} stamped · ${s.auto} not asked (${s.surrenderPct}%)`;
  const sess = sid ? summarize(rows.filter(r => r.sid === sid)) : null;
  const dayLine = `${dot(day.surrenderPct)} today ${fmt(day)}`;
  process.stdout.write(sess && sess.total > 0 ? `${dot(sess.surrenderPct)} session ${fmt(sess)}  │  ${dayLine}\n` : `${dayLine}\n`);
});
process.stdin.resume();
