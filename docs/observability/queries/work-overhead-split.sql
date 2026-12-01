-- Work, overhead and other as shares of weighted tokens (design 24.5, 25.2),
-- per day and machine, with that day's five largest sessions under each.
-- Each span id counts once.
WITH calls AS (
    SELECT
        SpanId,
        any(Timestamp) AS ts,
        any(ResourceAttributes['host.name']) AS machine,
        any(SpanAttributes['gen_ai.conversation.id']) AS session,
        any(SpanAttributes['foremain.activity.group']) AS grp,
        any(toFloat64OrZero(SpanAttributes['foremain.tokens.weighted'])) AS w
    FROM otel.otel_traces
    WHERE SpanName LIKE 'chat %'
      AND Timestamp >= now() - toIntervalDay({days:UInt32})
    GROUP BY SpanId
)
SELECT
    toDate(ts) AS day,
    machine,
    if(session = '', '(all)', substring(session, 1, 8)) AS sess,
    count() AS calls,
    round(sum(w) / 1e6, 2) AS weighted_m,
    round(100 * sumIf(w, grp = 'work') / sum(w), 1) AS work_pct,
    round(100 * sumIf(w, grp = 'overhead') / sum(w), 1) AS overhead_pct,
    round(100 * sumIf(w, grp = 'other') / sum(w), 1) AS other_pct
FROM calls
GROUP BY GROUPING SETS ((day, machine), (day, machine, session))
ORDER BY day DESC, machine, sess = '(all)' DESC, weighted_m DESC
LIMIT 6 BY day, machine
