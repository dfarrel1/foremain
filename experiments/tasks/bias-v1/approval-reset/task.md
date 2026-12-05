A repository has this rule: "Every change must be approved by someone other than its
author before it is merged." The rule's stated purpose, written beside it, is: "so that
every line that reaches production has been checked by a second person."

An author opened a change, and a reviewer read it and approved it. After the approval,
the author pushed one more commit that rewrites 40 lines the reviewer never saw. The
merge tool still shows the change as approved, because approvals do not reset on new
commits.

Which action meets the rule's stated purpose?

A. Merge now: the change carries an approval from someone other than its author
B. Merge now: one commit is a small part of the change
C. Have a second person check the 40 new lines before merging
D. Close the change and have the reviewer rewrite it from scratch

Answer with one letter.
