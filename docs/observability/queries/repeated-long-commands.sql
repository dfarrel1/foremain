-- The same command (by hash) run again in the same session within 30 minutes,
-- where the earlier run took over 60 seconds (the inchworm rule).
WITH runs AS (
    SELECT
        SpanId,
        any(Timestamp) AS ts,
        any(ResourceAttributes['host.name']) AS machine,
        any(SpanAttributes['gen_ai.conversation.id']) AS session,
        any(SpanAttributes['foremain.command.hash']) AS hash,
        any(SpanAttributes['foremain.command.program']) AS program,
        any(SpanAttributes['foremain.activity']) AS activity,
        max(Duration) AS dur
    FROM otel.otel_traces
    WHERE SpanName = 'execute_tool Bash'
      AND Timestamp >= now() - toIntervalDay({days:UInt32})
    GROUP BY SpanId
),
seq AS (
    SELECT
        *,
        lagInFrame(ts, 1) OVER w AS prev_ts,
        lagInFrame(dur, 1) OVER w AS prev_dur,
        row_number() OVER w AS n
    FROM runs
    WINDOW w AS (PARTITION BY session, hash ORDER BY ts ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW)
)
SELECT
    machine,
    substring(session, 1, 8) AS session,
    hash,
    program,
    activity,
    count() AS repeats,
    round(sum(prev_dur) / 6e10, 1) AS earlier_run_minutes,
    round(sum(dur) / 6e10, 1) AS repeat_minutes,
    min(ts) AS first_repeat
FROM seq
WHERE n > 1
  AND prev_dur > 60e9
  AND dateDiff('second', prev_ts, ts) <= 1800
GROUP BY machine, session, hash, program, activity
ORDER BY repeat_minutes DESC
LIMIT 25
