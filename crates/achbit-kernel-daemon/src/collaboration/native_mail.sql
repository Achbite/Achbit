-- Both paths identify the consuming native run. A generic recipient-level ACK
-- cannot assign historical mail to a particular attempt.
SELECT j.payload_json->>'$.deliveryId',j.occurred_at FROM journal.session_events j
WHERE j.session_id=?6 AND j.run_id=?7 AND j.event_type='agent.message.received'
  AND EXISTS (SELECT 1 FROM collab_session_identity WHERE project_id=?1 AND session_id=?6)
UNION
SELECT d.id,(SELECT min(e.at) FROM collab_events e WHERE e.project=?1 AND e.type='message.acknowledged'
    AND e.payload->>'$.deliveryId'=d.id AND e.payload->>'$.source'='recovery_input' AND e.payload->>'$.runId'=?7)
FROM collab_attempts a JOIN collab_deliveries d
  ON d.project=a.project AND d.id=a.data->>'$.recoveryDeliveryId' AND d.ack=1
WHERE a.project=?1 AND a.id=?4 AND a.session=?6 AND a.run=?7
  AND EXISTS (SELECT 1 FROM journal.session_commands cmd WHERE cmd.session_id=?6 AND cmd.command_id=a.id
    AND cmd.command_json->>'$.type'='message.submit' AND cmd.reply_json->>'$.status'='accepted')
