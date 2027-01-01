# Skills

Each directory here is one skill: a `SKILL.md` whose description tells the agent when to load it, and sometimes a `references/` folder it reads on demand. Claude Code loads this folder in place through the foremAIn plugin; `foremain adapter install <harness>` copies it into the skills directory of Codex CLI, Gemini CLI, pi and Antigravity. This README is not a skill: every loader reads only the subdirectories that hold a `SKILL.md`.

The eval column counts the cases in [evals/](../evals/), each run with the skill installed and without it; the scores are in the [README](../README.md#skill-evals).

| Skill | When it fires | Eval cases |
|---|---|---|
| [ascii-art](ascii-art/SKILL.md) | Before drawing or editing any text picture: card art, box-and-arrow diagrams in Markdown, READMEs, design docs, PR text and replies; when one looks misaligned | None |
| [bus](bus/SKILL.md) | Before touching shared substrate (a live host, trunk, a shared deploy, a record number), when another session would act wrongly without what you learned, and to read, reply to or acknowledge messages from other sessions | 3 (`bus-*`) |
| [closeout](closeout/SKILL.md) | When the person asks to close out, clean up or wrap up, and when running `foremain track release` | 3 (`closeout-*`) |
| [coldstart](coldstart/SKILL.md) | At close-out, when work is unfinished or a service was stopped, so the next session resumes it | None |
| [design-work](design-work/SKILL.md) | Writing or revising a document others will read (design doc, spec, decision record, plan, runbook, report, handover), and when such a document is said to read badly | None |
| [handoff](handoff/SKILL.md) | Before a planned context clear, at a usage limit or permission boundary, before leaving a worktree with uncommitted work, and when a hook asks for a handoff | None |
| [inchworm](inchworm/SKILL.md) | When a slow job has failed twice with a different cause each time, before a slow run meant to test a hypothesis, and before an unattended loop | 6 ([inchworm/](../evals/inchworm/)) |
| [inchworm-review](inchworm-review/SKILL.md) | When `foremain review inchworm` runs it, when asked what yesterday wasted, and once a day on a multi-day program | 3 ([inchworm-review/](../evals/inchworm-review/)) |
| [instruction-frugality](instruction-frugality/SKILL.md) | Before adding or expanding a line in an agent instruction file (AGENTS.md, CLAUDE.md, GEMINI.md and similar), and when the file crosses its size gate | None |
| [leaf](leaf/SKILL.md) | When the work needs a person's answer of a fixed shape (approve a plan, pick an option, a few values), when the person is away from the terminal or on a phone, and when they ask for a page to answer | 3 (`leaf-*`) |
| [loose-end](loose-end/SKILL.md) | When work surfaces a real problem outside the task that does not block it, and at close-out before the open-items list | 3 (`loose-end-*`) |
| [memory](memory/SKILL.md) | Before writing a memory file, when the memory index was cut off or `foremain memory budget` reports it near its cap, and when asked to clean up memory | None |
| [merge-train](merge-train/SKILL.md) | When more than two sessions open pull requests to one repository at once, when PRs start conflicting after a merge, and before pushing a branch that changes a file other open PRs change | None |
| [reviewer](reviewer/SKILL.md) | Before opening a PR, from closeout and merge-train, and on a large change to review the plan first | None |
| [sessions](sessions/SKILL.md) | When sessions were lost, killed or closed and need reopening after a restart or crash; also the live session view | None |
| [team-lead](team-lead/SKILL.md) | Before starting a second agent on shared work, when steering another session, when a team has stalled, and before reporting a multi-agent program as done | None |
| [track](track/SKILL.md) | At the start of any session that may write in a repo with `.foremain.yaml`, before starting on an issue, when resuming or leaving work, and when asked which track a session is on | 3 (`track-*`) |
| [unschmuckify](unschmuckify/SKILL.md) | Before handing over work a person will read, when a draft is said to read like AI output, and at close-out | None |
| [visualization](visualization/SKILL.md) | Before making any diagram, figure, chart, animation or explainer, or any sound, voice or music for one, and when a figure in a document looks wrong | None |
