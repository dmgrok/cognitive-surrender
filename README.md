# Cognitive Surrender

[![CI](https://github.com/dmgrok/claude-cognitive-surrender/actions/workflows/ci.yml/badge.svg)](https://github.com/dmgrok/claude-cognitive-surrender/actions/workflows/ci.yml)

> *Are you reviewing Claude Code's tool calls, or just pressing [y]?*

> [!NOTE]
> **Experimental.** This is a research prototype, not a supported product. It is not published to npm, it relies on Claude Code hook behaviour that may change between releases, and the timing thresholds are heuristics rather than validated measures.

A CLI tool that hooks into Claude Code and measures how quickly you approve permission prompts. It classifies each tool call as **reviewed**, **rubber-stamped** (approved too fast), **denied** (you refused), or **not asked** (your permission mode, an allow rule or the auto-mode classifier decided for you). The goal isn't to shame — it's to surface data that sparks honest conversations about whether human review adds value in AI-assisted workflows.

## Background and credit

The term *cognitive surrender* is not ours. It comes from Steven Shaw and Gideon Nave, *Thinking — Fast, Slow, and Artificial: How AI is Reshaping Human Reasoning and the Rise of Cognitive Surrender* (The Wharton School, University of Pennsylvania, 2026; [SSRN 6097646](https://papers.ssrn.com/sol3/papers.cfm?abstract_id=6097646)): accepting an AI's output without forming an independent view of your own. Addy Osmani brought it to software engineering in [Cognitive Surrender](https://addyosmani.com/blog/cognitive-surrender/) (5 May 2026). This project is an independent, experimental attempt to measure one narrow, observable slice of it in Claude Code: how long you look at a permission prompt before approving. It is not affiliated with or endorsed by those authors.

## Install

Install from source. Requires Node.js >= 22 and a Rust toolchain ([rustup](https://rustup.rs)).

```bash
git clone https://github.com/dmgrok/claude-cognitive-surrender.git
cd claude-cognitive-surrender
npm ci
npm run build                          # builds dist/cli.js and dist/statusline.cjs
(cd hook && cargo build --release)     # builds hook/target/release/cs-hook
npm link                               # puts `cs` and `cognitive-surrender` on your PATH
cs install                             # adds hooks and the status line to ~/.claude/settings.json
```

Without `npm link`, run `node dist/cli.js install` instead. `cs install` registers absolute paths to the clone, so keep it in place, and it replaces any existing `statusLine` entry in `~/.claude/settings.json`. Restart Claude Code after installing — the hooks fire silently on every tool call.

To remove: `cs uninstall`, then `npm unlink -g cognitive-surrender`.

## Commands

```bash
cs stats              # Surrender rate and tool breakdown (last 7 days)
cs stats --days 30    # Longer window
cs streak             # Current and longest rubber-stamp streak
cs challenge          # Provocative summary of today's approvals
cs export             # Export stats as CSV, JSON, or Markdown
cs uninstall          # Remove hooks from settings.json
```

Output uses gradient bars, sparklines, and flame indicators — no extra dependencies, chalk only.

![cs stats dashboard](dashboard.png)

## How it works

Claude Code fires hook events in this order for every tool call ([hooks reference](https://code.claude.com/docs/en/hooks)):

```
PreToolUse ──► PermissionRequest ──► (you decide) ──► PostToolUse / PostToolUseFailure
     │               (only if a prompt is shown)
     └─► no prompt: runs straight to PostToolUse          auto mode refusal ──► PermissionDenied
```

- **Prompted calls.** `PreToolUse` records the call (by `tool_use_id`). `PermissionRequest` marks the moment the dialog appears; it has no `tool_use_id`, so it is paired with its call by tool name plus a salted hash of the input (oldest first, so parallel identical calls pair correctly). When the tool runs, your *decision time* is `PostToolUse time − duration_ms − prompt time` (`duration_ms` is the tool's own run time, which the docs say excludes the prompt). Under the threshold for that call's complexity = **rubber-stamped**, otherwise **reviewed**.
- **Refused prompts.** A call you refuse in the dialog fires no further tool event, so prompts that never ran are recorded as **denied** when the turn ends (`Stop`, `UserPromptSubmit` or `SessionEnd`).
- **Not asked.** A call that reaches `PostToolUse` without a prompt is recorded as **bypassed**, with its cause taken from the `permission_mode` Claude Code sends: `auto_mode`, `accept_edits`, `bypass_permissions`, `plan_mode`, `allow_rule` (default/dontAsk mode: an allow rule covered it) or `read_only` (Read, Glob, Grep and other tools that never prompt). An auto-mode classifier refusal (`PermissionDenied`) is **auto_denied**.
- **Questions.** Answering `AskUserQuestion` is not approving a tool call: it is logged as **answered** and kept out of every rate.

> **Note on auto mode.** Recent Claude Code versions start terminal sessions in `auto` mode, where a classifier approves most calls and you see few prompts. Your numbers then mostly show how much you delegated. Run `claude --permission-mode default` if you want to measure your own reviewing.

Stats show the full picture: *"Of 200 tool calls, 150 never asked you. Of the 50 that did, you rubber-stamped 40 and refused 3."*

## Status line

The status line (shown in Claude Code's bottom bar) reports your surrender rate as:

```
◐ session 4 reviewed · 1 denied · 6 stamped · 9 not asked (75%)  │  ◐ today …
```

The **surrender rate** is `(rubber_stamped + not asked) / calls`, where calls exclude read-only tools and answered questions. A session where every call was auto-approved shows 100%. The dot indicates severity: `●` < 30%, `◐` 30–60%, `○` > 60%.

## Scoring

**Complexity** is computed per tool call:
- Tool type: `Bash` (0.85), `Write` (0.75), `MultiEdit` (0.70), `Edit` (0.65), `Read` (0.10), `Glob/Grep/LS` (0.05)
- Input length: +0.10 for >500 chars, +0.10 for >2000
- Code content: +0.05 if the input contains code keywords

**Threshold** = `1000ms + (complexity × 5000ms)` — the minimum time you'd need to actually read what you're approving.

**Rubber-stamp rate** = rubber-stamped ÷ prompted decisions (reviewed + rubber-stamped + denied).
**Delegation share** = calls that never asked you ÷ calls (read-only tools and questions excluded).
**Cognitive Surrender Index (CSI)** = complexity-weighted rubber-stamp rate over prompted decisions (0–100); a denial counts as an engaged decision. 100 = total autopilot. `stats` and `export` use the same formula.

These thresholds are heuristics, not validated measures; the raw decision time (`time_ms`) and input size (`len`) are kept so you can re-score with your own.

## Data and privacy

Stored locally in `~/.cognitive-surrender/decisions/YYYY-MM-DD.jsonl` (UTC date), one JSON object per line:

```json
{"v":2,"ts":1794329021231,"sid":"…","agent":false,"tool":"Bash","mode":"default","verdict":"reviewed","cause":null,"time_ms":6383,"complexity":0.85,"threshold_ms":5250,"len":52}
```

- **No command text, file content, working directory or user name is written**, not even temporarily. Pairing state under `~/.cognitive-surrender/state/` keeps only the tool name, sizes and a SHA-256 of the input salted with a random per-install key, and is deleted as soon as the call is closed.
- `stats`, `challenge` and `streak` show tool names and times only.
- No network calls. Nothing leaves your machine.

## Development

```bash
npm ci
npm test                       # vitest unit tests (scoring, rates)
npm run build                  # tsup bundle into dist/
(cd hook && cargo test)        # Rust hook: replays documented event sequences
```

## The point

This tool doesn't answer whether rubber-stamping is *bad*. Maybe you trust the model. Maybe low-risk auto-approvals are fine. Maybe you're faster at reviewing than you think. The data lets you have that conversation with your team from a factual baseline instead of a vibe.

The question worth asking: *are you slowing things down, or catching things others would miss?*

## License

[MIT](LICENSE)
