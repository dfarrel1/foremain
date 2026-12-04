-- Peripheral drift (design 30.5) per day and machine, beside the day's
-- weighted tokens and session count on that machine. Drift rows are the
-- span events of each fleet check; the latest check of the day counts.
WITH checks AS (
    SELECT
        SpanId,
        any(toDate(Timestamp)) AS day,
        any(ResourceAttributes['host.name']) AS machine,
        any(Timestamp) AS ts,
        any(Events.Attributes) AS attrs
    FROM otel.otel_traces
    WHERE SpanName = 'peripheral.fingerprint'
      AND Timestamp >= now() - toIntervalDay({days:UInt32})
    GROUP BY SpanId
),
latest AS (
    SELECT day, machine, max(ts) AS ts FROM checks GROUP BY day, machine
),
drift AS (
    SELECT
        c.day AS day,
        c.machine AS machine,
        countIf(a['foremain.peripheral.severity'] = 'matters') AS matters,
        countIf(a['foremain.peripheral.severity'] = 'minor') AS minor
    FROM checks AS c
    INNER JOIN latest AS l ON c.day = l.day AND c.machine = l.machine AND c.ts = l.ts
    ARRAY JOIN c.attrs AS a
    GROUP BY day, machine
),
calls AS (
    SELECT
        SpanId,
        any(toDate(Timestamp)) AS day,
        any(ResourceAttributes['host.name']) AS machine,
        any(TraceId) AS trace,
        any(toFloat64OrZero(SpanAttributes['foremain.tokens.weighted'])) AS weighted
    FROM otel.otel_traces
    WHERE SpanName LIKE 'chat %'
      AND Timestamp >= now() - toIntervalDay({days:UInt32})
    GROUP BY SpanId
),
work AS (
    SELECT day, machine, round(sum(weighted) / 1e6, 2) AS weighted_mtokens, uniqExact(trace) AS sessions
    FROM calls
    GROUP BY day, machine
)
SELECT
    d.day AS day,
    d.machine AS machine,
    d.matters AS drift_matters,
    d.minor AS drift_minor,
    w.weighted_mtokens AS weighted_mtokens,
    w.sessions AS sessions
FROM drift AS d
LEFT JOIN work AS w ON d.day = w.day AND d.machine = w.machine
ORDER BY day DESC, machine
