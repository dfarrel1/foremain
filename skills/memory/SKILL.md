---
name: memory
description: "Keep an agent's file-based memory useful - write a memory, and keep the memory index under its size budget so it loads whole. Use before writing or updating a memory file, when the harness reports that the index was cut off or only partly loaded, when `foremain memory budget` reports the index near or over its cap, and when asked to clean up, compact or reorganize memory."
---

# Memory: one fact per file, an index under budget

Some harnesses keep a memory directory: one file per remembered fact, plus an
index file loaded at the start of every session. Others carry memory as a block
in their instruction file. The rules below hold for both; `foremain memory`
works where a harness has a memory directory.

The risk is silent truncation. When the index is over the harness's load cap,
the end of it is not loaded, and nothing says which entries were lost.

## Commands

```bash
foremain memory budget     # index size against this harness's cap, the longest entries, broken links, orphan files
foremain memory seed       # copy foremAIn's starter memories that are missing; never overwrites
```

Never estimate the index size by eye; run `budget`. Work to about 80 percent of
the cap, so ordinary additions do not cross it.

## Before a bulk rewrite: the store may be shared

Every session on the computer may write the same store, and none announces it.
If the index changed in the last few minutes, another session is in it: post on
the bus, do other work, and come back. Copy the index before any bulk rewrite.

## Pare-down, in yield order

Stop as soon as `budget` reports a size under target.

1. **Shorten the longest entries to about 120 characters.** An index entry is a
   hook and a link, not a summary. The detail is in the file, where a reader who
   follows the hook ends up anyway. The longest 20 entries usually carry more
   size than the shortest 80.
2. **Merge a run of same-topic entries into one labeled line**:
   `- Git: [signing](signing.md), [trailers](trailers.md), [rebase](rebase.md)`.
3. **Move stable background to an archive index**: a second index that is not
   loaded each session, reached by one pointer line from the main index.
   Finished projects and retired systems belong there.
4. **Delete what is wrong.** A superseded memory is worse than none. Remove the
   file and its index line together.

Do not reorganize sections, rename files or rewrite bodies during a compaction;
that is a different job.

## Recall without an index line

The index is not the only way back to a memory. Where the harness surfaces
memories by matching their `description`, a sharp description does the work.
Links between memories (by their `name`) let one recalled memory lead to its
neighbors. A file name that says what the file is about makes it findable by
search. So the index carries only the rules an agent must not act without;
everything else is reached by description, link or search.

Two things `budget` reports, worth fixing while you are there:

- **Broken links**: link to a memory's `name` value exactly. Make `name` the
  file name without its extension, so there is one spelling.
- **Orphans**: a file in no index and with a vague description is unreachable.
  Give it a description worth matching, or delete it.

## Writing a memory

One fact per file. Look for an existing file on the subject and update it
rather than adding a second; duplicates are the main way a store decays.

```markdown
---
name: <kebab-case, equal to the file name without .md>
description: <one line written to be matched: name the tool, flag or error text>
type: user | feedback | project | reference
---

<The fact. For feedback and project memories, follow with **Why:** and
**How to apply:**.>
```

Then add one index line of at most about 120 characters, hook first. If the
index is already over target, compact before adding.

Do not save what the repo already records (code structure, history, what a
runbook says). Save what was not obvious and cost something to learn. Never
save credentials or anything secret.
