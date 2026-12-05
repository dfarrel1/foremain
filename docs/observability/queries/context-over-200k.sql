-- Sessions whose context (all input of one model call) passed 200,000 tokens
-- (the context budget of design 25.1).
WITH calls AS (
    SELECT
        SpanId,
        any(Timestamp) AS ts,
        any(ResourceAttributes['host.name']) AS machine,
        any(SpanAttributes['gen_ai.conversation.id']) AS session,
        any(SpanAttributes['gen_ai.agent.name']) AS agent,
        any(SpanAttributes['vcs.repository.name']) AS repo,
        any(toUInt64OrZero(SpanAttributes['gen_ai.usage.input_tokens'])) AS ctx,
        any(toFloat64OrZero(SpanAttributes['foremain.tokens.weighted'])) AS w
    FROM otel.otel_traces
    WHERE SpanName LIKE 'chat %'
      AND Timestamp >= now() - toIntervalDay({days:UInt32})
    GROUP BY SpanId
)
SELECT
    machine,
    substring(session, 1, 8) AS session,
    any(repo) AS repo,
    count() AS calls,
    countIf(ctx > 200000) AS calls_over_200k,
    max(ctx) AS max_context,
    round(100 * sumIf(w, ctx > 200000) / sum(w), 1) AS weighted_pct_over,
    min(ts) AS first_call,
    max(ts) AS last_call
FROM calls
WHERE agent = 'main'
GROUP BY machine, session
HAVING max_context > 200000
ORDER BY calls_over_200k DESC
LIMIT 25
