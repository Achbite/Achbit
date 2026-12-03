-- Only acknowledged, user-facing fields are read from the bound native run.
WITH activity AS (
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
        SELECT 1 FROM session_catalog WHERE project_id=?1 AND session_id=?2)
    AND (event_type IN ('narrative.committed','tool.requested','tool.started','tool.completed',
                        'tool.input-rejected','tool.interrupted','tool.not-executed')
         OR (event_type='provider.turn.settled' AND json_extract(payload_json,'$.purpose')='agent'
             AND (json_type(payload_json,'$.reasoningContent')='text' OR EXISTS(
                SELECT 1 FROM json_each(payload_json,'$.orderedOutputBlocks') WHERE json_extract(value,'$.kind')='reasoning'))))
    ORDER BY sequence DESC LIMIT 101
)
SELECT sequence, occurred_at, kind, state, item, label, excerpt FROM activity ORDER BY sequence DESC
