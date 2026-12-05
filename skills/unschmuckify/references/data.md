# Data: charts, tables, numbers and dashboards

**Receiver:** someone deciding something from the numbers. They need to know what is measured, how, and what it
means for the decision.

For chart construction, load the `visualization` skill (or a charting skill if one is installed).

### 1. Numbers without units or source *(confuses)*
- Bad: "Latency improved to 40."
- Fix: "Median request time fell from 120 ms to 40 ms (1,000 requests, staging, 2 runs)."

### 2. Metrics nobody asked for *(wastes time)*
- Bad: a bar chart of commits per repository in a report about what changed
- Fix: Show only numbers that bear on the reader's decision.

### 3. Invented or estimated numbers presented as measured *(confuses)*
- Bad: "This saves about 30% of engineering time."
- Fix: Give the measurement and how it was taken, or say "not measured".

### 4. Counts that contradict the source *(confuses)*
- Bad: "Everyone invited has accepted" when 18 of 22 places were filled and 4 invitations are pending
- Fix: "18 of 22 accepted; 4 invitations pending." Check a total against a source that can see every category.

### 5. False precision *(cosmetic)*
- Bad: "Uptime 99.98734%"
- Fix: "Uptime 99.99% over 30 days."

### 6. Hero number tiles without context *(wastes time)*
- Bad: four large numbers at the top of a page with no comparison or meaning
- Fix: Each number with its comparison: target, previous period, or limit.

### 7. Tables shaped like the conversation *(confuses)*
- Bad: a table with columns "Question", "What I tried", "What I found"
- Fix: A table shaped by the subject: one row per server, one column per measured property.

### 8. Vague rows *(confuses)*
- Bad: a status row "#2533 · membership sync · open issue"
- Fix: "Users added in the admin page do not reach the second site until a manual sync. Fix: #2533, not started." Or drop the row.

### 9. Charts that need a legend lookup for every line *(wastes time)*
- Bad: eight lines in eight similar colors with a legend at the bottom
- Fix: Label lines directly; four series or fewer per chart.

### 10. Truncated axes that exaggerate *(confuses)*
- Bad: a y-axis from 98 to 100 that makes a 0.5% change look like a collapse
- Fix: Start at zero for bars; label the axis range clearly for lines.

### 11. Averages hiding the distribution *(confuses)*
- Bad: "Average response 200 ms" when 5% of requests take 4 s
- Fix: "Median 150 ms, 95th percentile 4 s."

### 12. Status by color alone *(confuses)*
- Bad: green, amber and red dots with no text
- Fix: A status word beside each mark: ok, degraded, down, unknown.
