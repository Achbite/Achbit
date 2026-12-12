-- Historical attempts retain their original status. A later success alone
-- cannot release a checkpoint. The queue receipt must identify its exact
-- successor and the same dependency, independently of process cleanup.
WITH RECURSIVE attempt_lifetime AS NOT MATERIALIZED (
    SELECT a.*,a.rowid AS ordinal,
        CASE WHEN a.status='waiting' AND a.data->>'$.registration.kind'!='native'
            AND json_type(a.data,'$.checkpoint')='text' AND json_type(a.data,'$.replyTo')='text'
        THEN EXISTS(SELECT 1 FROM collab_events e JOIN collab_attempts next
            ON next.project=e.project AND next.task=e.task AND next.id=e.attempt
            WHERE e.project=a.project AND e.task=a.task AND e.type='attempt.queued'
            AND e.payload->>'$.previousAttemptId'=a.id AND e.payload->>'$.replyTo'=a.data->>'$.replyTo'
            AND next.rowid>a.rowid AND next.data->>'$.previousAttemptId'=a.id)
        ELSE 0 END AS handed_off,
        (json_type(a.data,'$.externalProcessRelease') IS NOT NULL
            AND a.data->>'$.externalProcessRelease' IS NOT 'released')
        OR coalesce(a.data->>'$.registration.kind'!='native' AND a.status IN ('failed','cancelled') AND
            (instr(a.data->>'$.result','external_agent_cleanup_unconfirmed:')>0
             OR instr(a.data->>'$.result','external_agent_cleanup_failed:')>0
             OR instr(a.data->>'$.result','external_agent_guardian_wait:')>0
             OR a.data->>'$.result'='Host restarted before the external driver recorded an outcome'),0)
        AS unreleased
    FROM collab_attempts a
), outstanding_attempts AS NOT MATERIALIZED (
    SELECT * FROM attempt_lifetime
    WHERE unreleased OR (status IN ('queued','running','waiting') AND NOT handed_off)
)
