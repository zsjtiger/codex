WITH slots AS (
    SELECT s.environment_id AS pool, s.name, s.gateway_id AS gateway, e.name AS environment,
           w.name AS workspace, e.private_sandboxes AS isolated,
           CASE WHEN sampled_at > now()-interval '45 seconds' THEN metrics END AS metrics,
           s.sampled_at, s.lease_until
    FROM worker_sessions s JOIN environments e ON e.id=s.environment_id
    JOIN workspaces w ON w.id=e.workspace_id WHERE s.lease_until>now()
), active AS (
    SELECT t.id, t.gateway_id AS gateway, th.environment_id AS pool, t.executor_name AS worker,
           t.status, t.lease_until
    FROM turns t JOIN threads th ON th.id=t.thread_id
    WHERE t.status IN ('queued','running') AND t.dispatch_started_at IS NOT NULL
), nodes AS (
    SELECT g.id,g.started_at,g.last_seen,g.last_seen>now()-interval '45 seconds' AS online,
           (SELECT count(*) FROM slots WHERE gateway=g.id) AS workers,
           (SELECT count(*) FROM active WHERE gateway=g.id) AS jobs
    FROM gateway_nodes g
), workers AS (
    SELECT s.*,a.id AS job FROM slots s LEFT JOIN active a
        ON a.pool=s.pool AND a.worker=s.name AND a.gateway=s.gateway
), jobs AS (
    SELECT t.id, e.id AS pool,e.name AS environment,w.name AS workspace,t.created_at,
           coalesce(t.executor_name,th.executor_name) AS worker, t.gateway_id AS gateway,
           CASE WHEN t.status='queued' AND t.dispatch_started_at IS NOT NULL THEN 'starting' ELSE t.status END AS status,
           e.dispatch_paused AS paused,
           (t.seq=1 AND t.created_by IS NOT NULL AND t.created_by=th.created_by
            AND t.status='queued' AND t.dispatch_started_at IS NULL
            AND th.repo_id IS NULL AND th.codex_thread_id IS NULL
            AND NOT EXISTS(SELECT FROM turns x WHERE x.thread_id=th.id AND x.dispatch_started_at IS NOT NULL)) AS movable,
           (NOT e.dispatch_paused AND t.dispatch_started_at IS NULL AND NOT EXISTS(
              SELECT FROM slots s WHERE s.pool=e.id AND (th.executor_name IS NULL OR s.name=th.executor_name))) AS blocked
    FROM turns t JOIN threads th ON th.id=t.thread_id JOIN environments e ON e.id=th.environment_id
    JOIN workspaces w ON w.id=e.workspace_id
    WHERE e.private_sandboxes AND e.endpoint='worker://pool' AND t.status IN ('queued','running')
), page AS (
    SELECT * FROM jobs ORDER BY created_at,id LIMIT 30 OFFSET $2
)
SELECT jsonb_build_object(
 'current',$1::uuid,'at',now(),
 'nodes',coalesce((SELECT jsonb_agg(nodes ORDER BY last_seen DESC) FROM nodes),'[]'),
 'workers',coalesce((SELECT jsonb_agg(workers ORDER BY workspace,environment,name) FROM workers),'[]'),
 'jobs',coalesce((SELECT jsonb_agg(page ORDER BY created_at,id) FROM page),'[]'),
 'total',(SELECT count(*) FROM jobs),
 'blocked',(SELECT count(*) FROM jobs WHERE blocked),
 'expired',(SELECT count(*) FROM active WHERE lease_until<=now()),
 'failed',(SELECT count(*) FROM turns WHERE status='failed' AND error='execution lease expired; execution not replayed'
    AND completed_at>now()-interval '1 hour')
)
