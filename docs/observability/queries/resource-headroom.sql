-- Machine headroom (design 30.8) per hour and machine: the highest load
-- against cores, the least memory available, and per mount the least free
-- space and the shortest forecast to full, from the keeper's gauges.
WITH g AS (
    SELECT
        toStartOfHour(TimeUnix) AS hour,
        ResourceAttributes['host.name'] AS machine,
        MetricName AS name,
        Attributes['foremain.mount'] AS mount,
        Value AS value
    FROM otel.otel_metrics_gauge
    WHERE MetricName LIKE 'foremain.resource.%'
      AND TimeUnix >= now() - toIntervalDay({days:UInt32})
),
cpu AS (
    SELECT
        hour,
        machine,
        maxIf(value, name = 'foremain.resource.load') AS load_max,
        maxIf(value, name = 'foremain.resource.cores') AS cores,
        round(minIf(value, name = 'foremain.resource.mem.available') / 1073741824, 1) AS mem_free_gb_min
    FROM g
    GROUP BY hour, machine
),
disk AS (
    SELECT
        hour,
        machine,
        mount,
        round(minIf(value, name = 'foremain.resource.disk.available') / 1073741824, 1) AS disk_free_gb_min,
        round(minIf(value, name = 'foremain.resource.disk.full_in') / 3600, 1) AS full_in_hours_min
    FROM g
    WHERE mount != ''
    GROUP BY hour, machine, mount
)
SELECT
    c.hour AS hour,
    c.machine AS machine,
    c.load_max AS load_max,
    c.cores AS cores,
    c.mem_free_gb_min AS mem_free_gb_min,
    d.mount AS mount,
    d.disk_free_gb_min AS disk_free_gb_min,
    nullIf(d.full_in_hours_min, 0) AS full_in_hours_min
FROM cpu AS c
LEFT JOIN disk AS d ON c.hour = d.hour AND c.machine = d.machine
ORDER BY hour DESC, machine, mount
