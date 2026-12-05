---
name: loose-end
description: "File the thing you noticed but are not going to fix. Use whenever work surfaces a real problem that is outside the session's task and does not block it (a defect in a neighboring surface, a gap you had to route around, a check you started and could not finish, a config that is wrong but not wrong enough to stop for). Also use at close-out, before writing the open-items list, so every item on it has a tracked home. Not for the task you are doing, and not for anything blocking: fix that."
---

# Loose end: noticed is not filed until it is filed

A loose end that lives only in a session transcript is lost when the session
ends; the next person rediscovers it.

**The bar: could someone who was not in this session find it, understand it,
and act on it, without asking you?** If not, it is not filed.

## 1. Is it a loose end?

| The thing is | Do this |
|---|---|
| Blocking your task | Fix it. It is your task now. |
| Trivial and in a file you are already changing | Fix it. Filing costs more. |
| Real, outside your task, and nobody tracks it | **File it.** |
| Already tracked, or speculative | Drop it. Say so once in your summary. |

Not loose ends: work you are partway through (that belongs in your track record
or PR), and a hunch with no measurement (measure it, or say you did not).

## 2. Where it goes

The issue tracker of the repo the `origin` remote points at, unless the repo's
instruction file or docs name another register:

```bash
REPO="$(git remote get-url origin | sed -E 's|\.git$||; s|^.*[:/]([^/]+/[^/]+)$|\1|')"
```

Use a measured-defect register only when you have a measurement someone would
otherwise have to take again.

## 3. Check it is not already filed

Always, before writing. Duplicates split the discussion and each looks unowned.

```bash
gh issue list --repo "$REPO" --state all --search "<distinctive words>" --limit 10
```

Search for the distinctive noun (the flag, the file, the error string), not
your phrasing of the problem.

## 4. Write it so a cold reader can act

**The title is the claim, not the topic.**

| Bad title | Good title |
|---|---|
| API keys | Revoking a key in the admin page has no effect while the deploy config pins it |
| Catalog page is slow | Catalog page sends 629 requests per load |
| Check the other environment | Staging was never checked for the key override found in production |

Body, in this order, short:

```markdown
## What happened
What you observed, with real names: file:line, command, exact error text.
If you measured, the number, its units and how you got it. If not, say so.

## The gap
Why it matters, in one or two sentences.

## Where it came from
One line: found while doing <other thing>, not investigated further.
```

Label it (`bug`, `enhancement` or `chore`; `urgent` only if something is broken
for someone now; `needs-triage` so it gets routed), if the tracker uses labels.

```bash
gh issue create --repo "$REPO" --title "<the claim>" --body-file <file>.md --label bug --label needs-triage
```

## 5. Confirm before you file, once

Filing reaches the team's tracker and notifies watchers. Collect loose ends as
you go; before filing, show the person the one-line titles and ask once. File
the approved ones in one pass and report the issue numbers. Unanswered means not
filed, and your summary says so in those words.

## 6. Say where it went

Name every filed item, with its number, in the session summary and in the
close-out open-items table. Filing is what turns an OPEN item into an ASSIGNED
one.

## Refuses

- Filing a duplicate. Search first, every time.
- Filing a hunch. Measure it or say it is unmeasured.
- Filing to avoid small work in front of you.
- Filing silently.
