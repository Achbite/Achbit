-- Immutable command receipts and original input references identify the owner. Mutable
-- member bindings and mailbox inputs can block deletion, but never confer archive ownership.
WITH RECURSIVE selected(session) AS (SELECT value FROM json_each(?1)),
members(project,id) AS (
    SELECT project,id FROM collab_members WHERE session IN selected
    UNION SELECT m.project,m.id FROM collab_members m JOIN collab_members r ON r.project=m.project
        AND r.id=json_extract(m.data,'$.teamRootId') AND json_extract(r.data,'$.ownerSessionId') IN selected
), related(project,task,owned) AS (
    SELECT project,id,1 FROM collab_tasks WHERE
        json_extract(data,'$.ownerSessionId') IN selected OR
        json_extract(data,'$.userRequest.sessionId') IN selected OR
        json_extract(data,'$.opinionFor.sessionId') IN selected
    UNION
    SELECT project,json_extract(response,'$.id'),1 FROM collab_receipts
        WHERE actor!='@user' AND json_extract(body,'$.action') IN ('task.create','task.opinion')
        AND json_extract(body,'$.sessionId') IN selected
    UNION
    SELECT project,id,0 FROM collab_tasks WHERE (project,member) IN members
        OR (project,json_extract(data,'$.requestedBy')) IN members
    UNION
    SELECT project,task,0 FROM collab_attempts WHERE session IN selected
        OR json_extract(data,'$.proposedSessionId') IN selected
        OR json_extract(data,'$.recoverySessionId') IN selected
    UNION
    SELECT i.project,coalesce(a.task,i.wake_task),0
        FROM collab_external_inputs i JOIN collab_deliveries d ON d.project=i.project AND d.id=i.delivery
        LEFT JOIN collab_attempts a ON a.project=i.project AND a.id=i.attempt
        WHERE (d.project,d.sender) IN members OR (d.project,d.recipient) IN members
    UNION
    SELECT r.project,e.child,r.owned FROM related r JOIN edges e
        ON e.project=r.project AND e.parent=r.task
), edges(project,parent,child) AS (
    SELECT project,json_extract(data,'$.supervises.taskId'),id FROM collab_tasks
    UNION ALL SELECT project,json_extract(data,'$.opinionFor.taskId'),id FROM collab_tasks
    UNION ALL SELECT project,json_extract(data,'$.userRequest.taskId'),id FROM collab_tasks
        WHERE json_extract(data,'$.userRequest.taskId')!=id
    UNION ALL SELECT project,id,json_extract(data,'$.returnWakeId') FROM collab_tasks
    UNION ALL SELECT project,task,json_extract(data,'$.review.wakeTaskId') FROM collab_attempts
), matched AS (
    SELECT project,task,max(owned) AS owned FROM related WHERE task IS NOT NULL GROUP BY project,task
)
SELECT t.project,t.id,a.id,a.status,
       CASE WHEN json_type(t.data,'$.opinionFor')='object' THEN
            coalesce(a.session,json_extract(a.data,'$.proposedSessionId')) END,
       m.owned,a.run,
       (json_extract(a.data,'$.registration.kind')!='native' AND a.status IN ('failed','cancelled') AND
        (instr(json_extract(a.data,'$.result'),'external_agent_cleanup_unconfirmed:')>0
         OR instr(json_extract(a.data,'$.result'),'external_agent_cleanup_failed:')>0
         OR instr(json_extract(a.data,'$.result'),'external_agent_guardian_wait:')>0
         OR json_extract(a.data,'$.result')='Host restarted before the external driver recorded an outcome')),
       (json_type(a.data,'$.externalProcessRelease') IS NOT NULL
        AND a.data->>'$.externalProcessRelease' IS NOT 'released'),
       -- An external mailbox checkpoint remains 'waiting' in history even after a
       -- different attempt takes over. Only the recorded handoff, not a later
       -- success alone, proves that this attempt no longer owns the waiting task.
       CASE WHEN a.status='waiting' AND a.data->>'$.registration.kind'!='native'
            AND json_type(a.data,'$.checkpoint')='text' AND json_type(a.data,'$.replyTo')='text'
        THEN EXISTS(SELECT 1 FROM collab_events e JOIN collab_attempts next
             ON next.project=e.project AND next.task=e.task AND next.id=e.attempt
             WHERE e.project=a.project AND e.task=a.task AND e.type='attempt.queued'
             AND e.payload->>'$.previousAttemptId'=a.id AND e.payload->>'$.replyTo'=a.data->>'$.replyTo'
             AND next.rowid>a.rowid AND next.data->>'$.previousAttemptId'=a.id)
        ELSE 0 END
FROM matched m JOIN collab_tasks t ON t.project=m.project AND t.id=m.task
JOIN collab_attempts a ON a.project=t.project AND a.task=t.id
ORDER BY t.project,t.id,a.rowid
