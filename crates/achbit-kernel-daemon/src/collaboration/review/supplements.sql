-- A blocking reply is accepted before resolution. A deferred reply is queued
-- first, resolved, then accepted when the Session adopts the queued input.
-- Neither a resolution nor a queue entry on its own is submitted user text.
WITH run AS (
    SELECT (SELECT min(e.sequence) FROM journal.session_events e WHERE e.session_id=?1 AND e.run_id=?2
              AND e.event_type='run.settled') AS finish,
           CASE WHEN s.payload_json->>'$.inputMessageId'=?3 THEN s.sequence ELSE
               (SELECT m.sequence FROM journal.session_events m WHERE m.session_id=?1 AND m.run_id=?2
                    AND m.event_type='message.committed' AND m.payload_json->>'$.messageId'=?3) END AS origin
    FROM journal.session_events s WHERE s.session_id=?1 AND s.run_id=?2 AND s.event_type='run.started'
),
facts AS MATERIALIZED (
    SELECT e.sequence AS seq,e.event_type AS kind,e.payload_json AS body,
           e.payload_json->>'$.commandId' AS cmd,e.payload_json->>'$.interactionId' AS question,
           e.payload_json->>'$.messageId' AS message
    FROM run JOIN journal.session_events e ON e.session_id=?1 AND e.sequence>run.origin
         AND (run.finish IS NULL OR e.sequence<run.finish)
    WHERE (e.run_id=?2 OR (e.event_type='input.accepted' AND e.run_id IS NULL))
      AND e.event_type IN ('interaction.requested','interaction.resolved','input.queued','input.accepted','message.committed')
      AND (e.event_type!='message.committed' OR e.payload_json->>'$.role'='user')
      AND NOT EXISTS (SELECT 1 FROM journal.session_events x WHERE x.session_id=?1
          AND x.event_type='conversation.revised' AND x.sequence>e.sequence
          AND e.sequence BETWEEN x.payload_json->>'$.fromSequence' AND x.payload_json->>'$.throughSequence')
)
SELECT json_object('messageId',m.message,'interactionId',q.question,'prompt',q.body->>'$.prompt',
    'sequence',m.seq,'text',m.body->>'$.content','submitted',c.command_json->>'$.response',
    'optionLabel',(SELECT value->>'$.label' FROM json_each(q.body,'$.options') WHERE value->>'$.id'=r.body->>'$.response'))
FROM facts q
JOIN facts r ON r.kind='interaction.resolved' AND r.question=q.question AND r.seq>q.seq
JOIN journal.session_commands c ON c.session_id=?1 AND c.command_id=r.cmd
JOIN facts a ON a.kind='input.accepted' AND a.cmd=r.cmd AND a.seq>q.seq
JOIN facts m ON m.kind='message.committed' AND m.message=a.message AND m.seq>a.seq AND m.seq>r.seq
WHERE q.kind='interaction.requested' AND q.body->>'$.kind' IN ('question','confirmation')
    AND json_type(q.body,'$.prompt')='text' AND json_type(c.command_json,'$.response')='text'
    AND c.reply_json->>'$.status'='accepted' AND c.command_json->>'$.type'='interaction.respond'
    AND c.command_json->>'$.sessionId'=?1 AND c.command_json->>'$.runId'=?2
    AND c.command_json->>'$.commandId'=r.cmd AND c.command_json->>'$.interactionId'=q.question
    AND json_type(m.body,'$.content')='text' AND m.body->>'$.content'=a.body->>'$.text'
    AND a.body->>'$.text'=r.body->>'$.response' AND json_type(m.body,'$.assignmentTaskId') IS NULL
    AND json_type(m.body,'$.branchOrigin') IS NULL
    AND ((coalesce(q.body->>'$.mode','wait')='wait' AND a.seq<r.seq)
        OR (q.body->>'$.mode'='continue' AND a.seq>r.seq AND EXISTS (
            SELECT 1 FROM facts queued WHERE queued.kind='input.queued' AND queued.seq BETWEEN q.seq AND r.seq
            AND queued.question=q.question AND queued.cmd=r.cmd AND queued.message=m.message
            AND queued.body->>'$.text'=r.body->>'$.response')))
    AND NOT EXISTS(SELECT 1 FROM facts other WHERE
        (other.kind='interaction.requested' AND other.question=q.question AND other.seq!=q.seq)
        OR (other.kind='interaction.resolved' AND (other.question=q.question OR other.cmd=r.cmd) AND other.seq!=r.seq)
        OR (other.kind='input.accepted' AND (other.cmd=r.cmd OR other.message=m.message) AND other.seq!=a.seq)
        OR (other.kind='message.committed' AND other.message=m.message AND other.seq!=m.seq))
    -- An unrelated user message starts a different possible order. Do not
    -- assign later questions to both orders simply because they share a run.
    AND NOT EXISTS(SELECT 1 FROM facts other WHERE other.kind='message.committed' AND other.seq<q.seq
        AND NOT EXISTS(SELECT 1 FROM facts accepted JOIN facts reply ON reply.cmd=accepted.cmd
            WHERE accepted.kind='input.accepted' AND accepted.message=other.message
              AND reply.kind='interaction.resolved'))
ORDER BY m.seq
