-- Every span of one foremain lab experiment (docs/experiments.md 6.2), each
-- span once, for `foremain lab report --clickhouse`.
SELECT
    SpanName,
    SpanAttributes
FROM otel.otel_traces
WHERE SpanName LIKE 'lab.%'
  AND SpanAttributes['foremain.lab.experiment'] = {experiment:String}
ORDER BY Timestamp
LIMIT 1 BY TraceId, SpanId
