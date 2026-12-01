-- Hours sessions sat at a usage limit: from the limit notice to the session's
-- next model call. Stretches with no call yet are counted, not summed.
WITH waits AS (
    SELECT
        SpanId,
        any(Timestamp) AS ts,
        any(ResourceAttributes['host.name']) AS machine,
        any(SpanAttributes['foremain.limit.name']) AS lim,
        any(SpanAttributes['foremain.limit.open']) = 'true' AS open,
        max(Duration) AS dur
    FROM otel.otel_traces
    WHERE SpanName = 'usage_limit.wait'
      AND Timestamp >= now() - toIntervalDay({days:UInt32})
    GROUP BY SpanId
)
SELECT
    toDate(ts) AS day,
    machine,
    lim AS limit_name,
    countIf(NOT open) AS resumed,
    round(sumIf(dur, NOT open) / 3.6e12, 1) AS session_hours_waiting,
    round(quantileIf(0.5)(dur, NOT open) / 6e10, 0) AS median_minutes,
    countIf(open) AS not_resumed
FROM waits
GROUP BY day, machine, lim
ORDER BY day DESC, machine, lim
