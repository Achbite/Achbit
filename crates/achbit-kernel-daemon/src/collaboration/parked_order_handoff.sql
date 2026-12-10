-- Route an independent handoff to an unambiguous formal assignment in the same
-- human order. Exact question replies, task tickets and addressed replies keep
-- their own wake semantics. A second open assignment requires explicit routing.
WITH target AS (
    SELECT data->'$.userRequest' AS origin FROM collab_tasks
    WHERE project=?1 AND id=?3 AND member=?2
      AND (data->>'$.requestedBy' IS NOT NULL OR id=data->>'$.userRequest.taskId')
), open_work AS (
    SELECT t.id FROM collab_tasks t, target
    WHERE t.project=?1 AND t.member=?2 AND t.status IN ('queued','running','waiting')
      AND (t.data->>'$.requestedBy' IS NOT NULL OR t.id=target.origin->>'$.taskId')
      AND t.data->>'$.userRequest.sessionId' IS target.origin->>'$.sessionId'
      AND t.data->>'$.userRequest.messageId' IS target.origin->>'$.messageId'
      AND t.data->>'$.userRequest.taskId' IS target.origin->>'$.taskId'
), letters AS (
    SELECT d.id,d.seq,coalesce(src.data->'$.userRequest',e.payload->'$.userRequest') AS origin
    FROM collab_deliveries d JOIN collab_events e USING(project,seq)
    LEFT JOIN collab_tasks src ON src.project=e.project AND src.id=e.task
    WHERE d.project=?1 AND d.recipient=?2 AND d.sender!=d.recipient AND d.ack=0
      AND e.type='message.sent' AND e.payload->>'$.type' IN ('handoff','message') AND e.payload->>'$.replyTo' IS NULL
      AND NOT EXISTS(SELECT 1 FROM collab_external_inputs i WHERE i.project=d.project AND i.delivery=d.id
          AND (i.state!='scheduled' OR i.attempt IS NOT NULL))
)
SELECT l.id FROM letters l, target t
WHERE (SELECT count(*) FROM open_work)=1
  AND EXISTS(SELECT 1 FROM collab_events out WHERE out.project=?1 AND out.task=?3
      AND out.type='message.sent' AND out.payload->>'$.from'=?2 AND out.payload->>'$.messageId'=?4
      AND out.payload->>'$.type' IN ('ready','status','update','handoff'))
  AND l.origin->>'$.sessionId' IS t.origin->>'$.sessionId'
  AND l.origin->>'$.messageId' IS t.origin->>'$.messageId'
  AND l.origin->>'$.taskId' IS t.origin->>'$.taskId'
ORDER BY l.seq
