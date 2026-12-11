-- Replace the native CTE with an empty set on stores built without a Session journal.
WITH native_mail(delivery,at) AS (/* native-mail */),
received(delivery,at) AS (
  -- The IO adapter may acknowledge input after the model has already replied.
  -- Only a confirmed intake unlocks its own earlier offer as the display time.
  SELECT ack.payload->>'$.deliveryId',coalesce((
    SELECT offer.at FROM collab_events offer
    WHERE offer.project=ack.project AND offer.member=ack.member AND offer.task=ack.task AND offer.attempt=ack.attempt
      AND offer.type='message.external.offered' AND json_extract(offer.payload,'$.deliveryId')=ack.payload->>'$.deliveryId'
      AND offer.seq<ack.seq ORDER BY offer.seq DESC LIMIT 1
  ),ack.at)
  FROM collab_events ack WHERE ack.project=?1 AND ack.member=?3 AND ack.task=?8 AND ack.attempt=?4
    AND ack.type IN ('message.external.accepted','message.acknowledged')
  UNION SELECT delivery,at FROM native_mail
), authored(audit,sent,received_at,loop_input) AS (
  SELECT e.seq,1,NULL,0 FROM collab_events e
  WHERE e.project=?1 AND e.type='message.sent' AND e.member=?3 AND e.task=?8 AND e.attempt=?4
  UNION ALL
  SELECT d.seq,0,r.at,EXISTS (
    SELECT 1 FROM collab_external_inputs i
    WHERE i.project=d.project AND i.delivery=d.id AND i.wake_task=?8 AND i.attempt=?4 AND i.state='accepted'
  ) FROM received r JOIN collab_deliveries d ON d.project=?1 AND d.id=r.delivery AND d.recipient=?3
), page AS (
  SELECT b.seq,b.at,e.payload,e.member,max(a.sent) AS sent,min(a.received_at) AS received_at,max(a.loop_input) AS loop_input
  FROM authored a JOIN collab_session_bus b ON b.project=?1 AND b.audit_seq=a.audit AND b.session=?2
  JOIN collab_events e ON e.project=?1 AND e.seq=a.audit
  WHERE b.seq<?5 AND e.type='message.sent' AND e.payload->>'$.type'!='task.result'
  GROUP BY b.seq ORDER BY b.seq DESC LIMIT 25
)
SELECT json_patch(json_object('messageId',pg.payload->>'$.messageId','sequence',pg.seq,'createdAt',pg.at,
  'direction',CASE WHEN pg.sent=1 THEN 'sent' ELSE 'received' END,'type',pg.payload->>'$.type',
  'sender',json_object('id',pg.member,'name',coalesce(s.data->>'$.name',pg.member)),
  'recipients',json((SELECT json_group_array(json_object('id',addr.value,'name',coalesce(m.data->>'$.name',addr.value)))
    FROM json_each(CASE WHEN pg.sent=1 THEN pg.payload->'$.to' ELSE json_array(?3) END) addr
    LEFT JOIN collab_members m ON m.project=?1 AND m.id=addr.value)),
  'text',coalesce(body.text,pg.payload->>'$.text')),
  json_object('replyTo',pg.payload->>'$.replyTo','receivedAt',CASE WHEN pg.sent=0 THEN pg.received_at END,
              'readerInput',CASE WHEN pg.sent=0 AND pg.loop_input=1 THEN json('true') END))
FROM page pg
LEFT JOIN collab_members s ON s.project=?1 AND s.id=pg.member
LEFT JOIN collab_message_contents body ON body.project=?1 AND body.message=pg.payload->>'$.messageId'
ORDER BY pg.seq DESC
