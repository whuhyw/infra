-- One durable synchronization state per room, not a general-purpose job queue.
-- Retry deadlines are process-local and deliberately do not survive restart.
CREATE TABLE room_sync_state (
    room_id TEXT PRIMARY KEY NOT NULL REFERENCES subscriptions(room_id) ON DELETE CASCADE,
    usage_through TEXT,
    daily_completed_on TEXT,
    backfill_next_end TEXT,
    backfill_status TEXT NOT NULL DEFAULT 'pending'
        CHECK (backfill_status IN ('pending', 'running', 'completed', 'failed')),
    backfill_started_at TEXT,
    backfill_updated_at TEXT NOT NULL,
    backfill_error TEXT
);

-- Do not trust MAX(date): existing records may contain gaps after downtime.
-- Old releases did not persist a backfill cursor, so unfinished backfills must
-- start from yesterday once. Completed history and all readings are retained.
INSERT INTO room_sync_state (
    room_id, usage_through, backfill_next_end, backfill_status,
    backfill_started_at, backfill_updated_at, backfill_error
)
SELECT s.room_id,
       date(s.subscribed_at, '+8 hours', '-2 days'),
       CASE WHEN j.status = 'completed' THEN NULL
            ELSE date('now', '+8 hours', '-1 day') END,
       CASE WHEN j.status = 'running' THEN 'pending'
            ELSE COALESCE(j.status, 'pending') END,
       j.started_at,
       COALESCE(j.updated_at, s.subscribed_at),
       CASE WHEN j.error IS NOT NULL THEN '历史回填暂时失败，将自动重试' END
FROM subscriptions AS s
LEFT JOIN backfill_jobs AS j ON j.room_id = s.room_id;

DROP TABLE backfill_jobs;
