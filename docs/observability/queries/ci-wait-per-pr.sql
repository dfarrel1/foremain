-- Time spent inside model turns polling or waiting on CI, per PR number:
-- tool calls of class ci-poll or wait whose command names a PR.
WITH polls AS (
    SELECT
        SpanId,
        any(Timestamp) AS ts,
        any(SpanAttributes['gen_ai.conversation.id']) AS session,
        any(SpanAttributes['vcs.repository.name']) AS repo,
        any(SpanAttributes['foremain.pr.number']) AS pr,
        any(SpanAttributes['foremain.activity']) AS activity,
        max(Duration) AS dur
    FROM otel.otel_traces
    WHERE SpanName LIKE 'execute_tool %'
      AND SpanAttributes['foremain.pr.number'] != ''
      AND SpanAttributes['foremain.activity'] IN ('ci-poll', 'wait')
      AND Timestamp >= now() - toIntervalDay({days:UInt32})
    GROUP BY SpanId
)
SELECT
    repo,
    pr,
    count() AS polls,
    uniqExact(session) AS sessions,
    round(sum(dur) / 6e10, 1) AS wait_minutes,
    round(max(dur) / 6e10, 1) AS longest_minutes,
    min(ts) AS first_poll,
    max(ts) AS last_poll
FROM polls
GROUP BY repo, pr
ORDER BY wait_minutes DESC
LIMIT 25
