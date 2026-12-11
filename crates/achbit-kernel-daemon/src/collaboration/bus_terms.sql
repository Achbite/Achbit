-- One scope row is returned even when several keys and business facts match.
AND (
    b.seq IN (
        SELECT seq FROM collab_bus_keys
        WHERE project=?1 AND session=?2 AND kind IN ('object','messageType','tag','messageId')
          AND achbit_bus_matches(value)
    )
    OR achbit_bus_matches(
        b.type, 'event:' || b.audit_seq, b.member, b.task, b.attempt,
        b.payload->>'$.summary', b.payload->>'$.messageType', b.payload->>'$.payload.subject',
        b.payload->>'$.payload.title', b.payload->>'$.payload.text', b.payload->>'$.payload.note',
        b.payload->>'$.payload.message.title', b.payload->>'$.payload.message.text'
    )
    OR EXISTS (
        SELECT 1 FROM collab_tasks t WHERE t.project=b.project AND t.id=b.task
          AND achbit_bus_matches(t.data->>'$.title')
    )
    OR EXISTS (
        SELECT 1 FROM collab_events a WHERE a.project=b.project AND a.seq=b.audit_seq
          AND achbit_bus_matches(a.payload->>'$.subject', a.payload->>'$.title',
              a.payload->>'$.text', a.payload->>'$.note', a.payload->>'$.reason',
              a.payload->>'$.message.subject', a.payload->>'$.message.title', a.payload->>'$.message.text')
    )
    OR (b.type IN ('message.sent','message.review.submitted') AND EXISTS (
        SELECT 1 FROM collab_message_contents m
        WHERE m.project=b.project AND m.message=b.payload->>'$.messageId' AND achbit_bus_matches(m.text)
    ))
    OR ((b.type IN ('attempt.succeeded','attempt.failed','attempt.cancelled') OR b.payload->>'$.messageType'='task.result')
        AND EXISTS (SELECT 1 FROM collab_attempts a WHERE a.project=b.project AND a.id=b.attempt AND a.task=b.task
                    AND achbit_bus_matches(a.data->>'$.result')))
    OR EXISTS (
        SELECT 1 FROM collab_deliveries d WHERE d.project=b.project AND d.seq=b.audit_seq
          AND achbit_bus_matches(d.id)
    )
)
