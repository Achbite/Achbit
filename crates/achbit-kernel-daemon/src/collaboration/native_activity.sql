-- Only a committed message with a matching accepted public command can be human
-- input to this native assignment. Vendor prompts do not go through this journal.
WITH human AS (
    SELECT msg.sequence, msg.occurred_at, 'message' AS kind, 'completed' AS state,
        msg.payload_json->>'$.messageId' AS item, NULL AS label, msg.payload_json->>'$.content' AS excerpt,
        'user' AS role, 'achbit.userInput' AS source
    FROM journal.session_events msg
    WHERE msg.session_id=?2 AND msg.run_id=?3 AND msg.sequence<?4 AND msg.event_type='message.committed'
      AND msg.payload_json->>'$.role'='user' AND json_type(msg.payload_json,'$.content')='text'
      AND msg.payload_json->>'$.assignmentTaskId' IS NULL
      AND EXISTS (SELECT 1 FROM collab_session_identity WHERE project_id=?1 AND session_id=?2)
      AND EXISTS (
        SELECT 1 FROM journal.session_events accepted
        JOIN journal.session_commands cmd ON cmd.session_id=accepted.session_id AND cmd.command_id=accepted.payload_json->>'$.commandId'
        WHERE accepted.session_id=msg.session_id AND accepted.event_type='input.accepted' AND accepted.sequence<msg.sequence
          AND (accepted.run_id IS NULL OR accepted.run_id=msg.run_id) AND accepted.payload_json->>'$.messageId'=msg.payload_json->>'$.messageId'
          AND accepted.payload_json->>'$.text'=msg.payload_json->>'$.content' AND cmd.reply_json->>'$.status'='accepted'
          AND cmd.command_id!=?5 AND (cmd.command_json->>'$.runId' IS NULL OR cmd.command_json->>'$.runId'=msg.run_id)
          AND ((cmd.command_json->>'$.type'='message.submit' AND NOT EXISTS (
                  SELECT 1 FROM collab_attempts system WHERE system.project=?1 AND system.id=cmd.command_id))
              OR (cmd.command_json->>'$.type'='interaction.respond' AND EXISTS (
                  SELECT 1 FROM journal.session_events q WHERE q.session_id=msg.session_id AND q.run_id=msg.run_id
                    AND q.event_type='interaction.resolved' AND q.payload_json->>'$.commandId'=cmd.command_id
                    AND q.payload_json->>'$.interactionId'=cmd.command_json->>'$.interactionId'))
              OR (cmd.command_json->>'$.type'='plan.respond' AND cmd.command_json->>'$.response.kind'='requestRevision'
                  AND EXISTS (SELECT 1 FROM journal.session_events q WHERE q.session_id=msg.session_id AND q.run_id=msg.run_id
                    AND q.event_type='plan.revision.requested' AND q.payload_json->>'$.commandId'=cmd.command_id)))
      )
      AND NOT EXISTS (SELECT 1 FROM journal.session_events started WHERE started.session_id=?2 AND started.run_id=?3
          AND started.event_type='run.started' AND started.payload_json->>'$.inputMessageId'=msg.payload_json->>'$.messageId')
    ORDER BY msg.sequence DESC LIMIT 101
),
activity AS (
    SELECT sequence, occurred_at, call_id,
        CASE event_type
            WHEN 'narrative.committed' THEN 'message'
            WHEN 'provider.turn.settled' THEN 'reasoning'
            ELSE 'tool' END AS kind,
        CASE event_type
            WHEN 'tool.requested' THEN 'requested'
            WHEN 'tool.started' THEN 'running'
            WHEN 'tool.completed' THEN json_extract(payload_json,'$.record.outcome')
            WHEN 'tool.input-rejected' THEN 'denied'
            WHEN 'tool.interrupted' THEN 'indeterminate'
            WHEN 'tool.not-executed' THEN 'skipped'
            ELSE 'completed' END AS state,
        CASE event_type
            WHEN 'narrative.committed' THEN json_extract(payload_json,'$.narrativeId')
            WHEN 'provider.turn.settled' THEN json_extract(payload_json,'$.providerRequestId')
            ELSE call_id END AS item,
        coalesce(json_extract(payload_json,'$.toolName'), json_extract(payload_json,'$.record.toolName'),
                 json_extract(payload_json,'$.rejection.toolName')) AS label,
        CASE WHEN event_type='narrative.committed' THEN substr(json_extract(payload_json,'$.content'),1,512)
             WHEN event_type='provider.turn.settled' THEN (
                  SELECT substr(json_extract(summary.value,'$.text'),1,512)
                  FROM json_each(payload_json,'$.orderedOutputBlocks') block, json_each(block.value,'$.item.summary') summary
                  WHERE json_extract(block.value,'$.kind')='reasoning' AND summary.type='object'
                    AND json_extract(summary.value,'$.type')='summary_text' AND json_type(summary.value,'$.text')='text'
                  LIMIT 1) END AS excerpt
    FROM journal.session_events
    WHERE session_id=?2 AND run_id=?3 AND sequence<?4 AND EXISTS (
        SELECT 1 FROM collab_session_identity WHERE project_id=?1 AND session_id=?2)
    AND (event_type IN ('narrative.committed','tool.requested','tool.started','tool.completed',
                        'tool.input-rejected','tool.interrupted','tool.not-executed')
         OR (event_type='provider.turn.settled' AND json_extract(payload_json,'$.purpose')='agent'
             AND (json_type(payload_json,'$.reasoningContent')='text' OR EXISTS(
                SELECT 1 FROM json_each(payload_json,'$.orderedOutputBlocks') WHERE json_extract(value,'$.kind')='reasoning'))))
    ORDER BY sequence DESC LIMIT 101
)
SELECT sequence, occurred_at, kind, state, item, label, excerpt,
    CASE WHEN kind='message' THEN 'assistant' END AS role,NULL AS source FROM activity
UNION ALL SELECT sequence, occurred_at, kind, state, item, label, excerpt, role, source FROM human
ORDER BY sequence DESC LIMIT 101
