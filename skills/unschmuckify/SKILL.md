---
name: unschmuckify
description: "Use at three moments: (1) just before handing over finished work that a person will read or use - a document, report, page, PR or commit text, a message or email to people, a figure, a sound, UI copy or CLI output text; (2) when a person says a draft is confusing, full of jargon, too clever, or reads like AI output; (3) at close-out, on the summary and report. Checks the draft for the habits AI agents leave in work meant for people: references that only make sense inside the session, invented codes, slang presented as industry terms, non sequiturs, cleverness, performed care, needless questions, filler. Do not use for scratch notes, code still in progress, tool calls, quick chat answers that are already plain, or messages between agents that no person will read. If the draft is already plain, the answer is no change."
---

# Unschmuckify

Remove the habits that make AI-written work hard for a person to use. One pass, at the end, on work a person
will receive. It never rewrites work that is already plain, and it never runs on work in progress.

## When it runs

- **Runs:** before handing over a finished deliverable for a person; when a person flags a draft as confusing;
  at close-out on the summary and the report.
- **Does not run:** scratch work, code in progress, tool calls, a short chat answer that is already plain,
  agent-to-agent mechanics that will not reach a person. No hook and no gate: this skill is loaded by its
  description only.

## Core check (every domain)

1. **Cold reader.** Every name, code and term is either something the reader can look up (a file, host,
   command, product, issue number with what it is) or defined in the same text. No session shorthand.
2. **Plain words.** No slang presented as industry vocabulary, no idioms, no coined terms. Scan list: `references/words.tsv`.
3. **Connected.** Each sentence follows from the question or the sentence before. No non sequiturs.
4. **Information, not tone.** Cut performed care, candor, cleverness, zingers and closing beats.
5. **Decide, do not ask.** Only questions the reader alone can answer, each saying what the thing is and what each answer does.
6. **True and checked.** Status words match what was verified; numbers have units and a source.
7. **Shaped for the receiver.** The answer first; the length fits the reader's time; nothing addressed to anyone else inside the deliverable.
8. **Leave good work alone.** If nothing fails the checks above, report "no change" and stop. Fix only the lines that fail.

## Scan (advisory)

`foremain prose scan <file>` flags phrases from `references/words.tsv`, acronyms the file never spells out,
and short codes (such as `a5` or `F-199`) to check that the reader knows what they name. It skips code blocks,
inline code and lines that start with `Bad:`. It always exits 0. Each hit is a prompt to look, not a verdict:
a term that is defined, or a word used in its plain meaning, stays.

## Domain catalogs

Open only the file for the deliverable at hand. Each lists 12 to 17 habits with a bad example, a rewrite and a severity.

| Deliverable | Receiver | File |
|---|---|---|
| Chat replies, status messages, questions | the person running the session | `references/chat.md` |
| Sentences and word choice, in any domain | any reader | `references/writing.md` |
| Documents, reports, briefs, pages | a cold reader with minutes | `references/documents.md` |
| Email, chat posts, issue comments to people | a person outside the session | `references/messages.md` |
| Commit messages, PRs, reviews, issues | the reviewer and a future maintainer | `references/commits-and-prs.md` |
| Finished code, comments, names, tests | the next maintainer | `references/code.md` |
| Diagrams, figures, ASCII art | a viewer with seconds | `references/illustrations.md` |
| Sound effects, music, voice | a listener who hears it once | `references/sound.md` |
| Charts, tables, numbers, dashboards | a person deciding from the numbers | `references/data.md` |
| Interface copy, layout, color | a user mid-task | `references/ui.md` |
| CLI output, logs, errors, progress | the person at the terminal | `references/terminal.md` |
| Briefs and prompts for agents, skills | the agent, then the person who reads its output | `references/briefs.md` |

Related skills: `design-work` for intent and structure of design documents (its section 2 is the rule; these
files are the full catalog), `visualization` for building and checking figures and their sound.
