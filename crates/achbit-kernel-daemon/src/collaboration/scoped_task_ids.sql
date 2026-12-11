-- Trace historical ownership from Host-recorded origins. A manager's current team,
-- a reusable worker session, and a dependency do not identify the original caller.
WITH RECURSIVE tasks(id,data) AS (
    SELECT id,data FROM collab_tasks WHERE project=?1
), edges(parent,child) AS (
    SELECT json_extract(data,'$.supervises.taskId'),id FROM tasks WHERE json_type(data,'$.supervises.taskId')='text'
    UNION ALL SELECT json_extract(data,'$.opinionFor.taskId'),id FROM tasks WHERE json_type(data,'$.opinionFor.taskId')='text'
    UNION ALL SELECT json_extract(data,'$.userRequest.taskId'),id FROM tasks WHERE json_extract(data,'$.userRequest.taskId')!=id
    UNION ALL SELECT id,json_extract(data,'$.returnWakeId') FROM tasks WHERE json_type(data,'$.returnWakeId')='text'
    UNION ALL SELECT task,json_extract(data,'$.review.wakeTaskId') FROM collab_attempts
        WHERE project=?1 AND json_type(data,'$.review.wakeTaskId')='text'
), receipts(task,session) AS (
    -- Legacy coordinator receipts may predate original-message links. Only a
    -- Host-created coordinator identity can attest that a root issued the command.
    SELECT json_extract(r.response,'$.id'),m.session FROM collab_receipts r
        JOIN collab_members m ON m.project=r.project AND m.id=r.actor AND json_extract(m.data,'$.plannerMandate')=1
        WHERE r.project=?1 AND m.id='coordinator-'||m.session AND json_extract(r.body,'$.sessionId')=m.session
        AND json_extract(r.body,'$.action') IN ('task.create','task.opinion')
        AND NOT EXISTS (SELECT 1 FROM collab_attempts a WHERE a.project=r.project AND a.session=m.session
            AND a.run=json_extract(r.body,'$.runId'))
), origins(task,session) AS MATERIALIZED (
    SELECT t.id,coalesce(json_extract(t.data,'$.ownerSessionId'),json_extract(t.data,'$.userRequest.sessionId'),
                        json_extract(t.data,'$.opinionFor.sessionId'),r.session)
        FROM tasks t LEFT JOIN receipts r ON r.task=t.id
), roots(task,session) AS (
    SELECT task,session FROM origins o WHERE session IS NOT NULL OR NOT EXISTS (SELECT 1 FROM edges WHERE child=o.task)
    UNION SELECT child,NULL FROM edges e WHERE NOT EXISTS (SELECT 1 FROM tasks WHERE id=e.parent)
    UNION -- Follow from one root at a time, probing the parent and child keys.
    -- Starting with all project tasks makes this recursive step quadratic.
    SELECT e.child,r.session FROM roots r CROSS JOIN edges e ON e.parent=r.task
        CROSS JOIN origins o ON o.task=e.child AND o.session IS NULL
)
-- An unowned contributor, or two conversations coalesced into one review wake,
-- prevents the body's disclosure in either conversation.
SELECT task FROM roots GROUP BY task HAVING count(session)=count(*) AND min(session)=?2 AND max(session)=?2
