-- The reviewer needs evidence from this delivery. A revision also keeps the
-- original attempt's directly cited consultation. Other tasks stay outside it.
WITH questions AS (
  SELECT e.seq,e.member,e.payload FROM collab_events e
  WHERE e.project=?1 AND e.task=?2 AND e.attempt IN (?3,?4) AND e.type='message.sent'
    AND e.payload->>'$.type'='question'
  ORDER BY e.seq DESC LIMIT 8
)
SELECT json_object(
  'questionId',q.payload->>'$.messageId','from',q.member,'to',json(q.payload->'$.to'),
  'question',substr(coalesce(qc.text,q.payload->>'$.text'),1,320),
  'answerId',a.payload->>'$.messageId','answerFrom',a.member,
  'answer',substr(coalesce(ac.text,a.payload->>'$.text'),1,640)
)
FROM questions q
LEFT JOIN collab_message_contents qc ON qc.project=?1 AND qc.message=q.payload->>'$.messageId'
LEFT JOIN collab_events a ON a.project=?1 AND a.type='message.sent' AND a.payload->>'$.type'='answer'
  AND a.payload->>'$.replyTo'=q.payload->>'$.messageId'
  AND a.member IN (SELECT value FROM json_each(q.payload,'$.to'))
  AND q.member IN (SELECT value FROM json_each(a.payload,'$.to'))
LEFT JOIN collab_message_contents ac ON ac.project=?1 AND ac.message=a.payload->>'$.messageId'
ORDER BY q.seq,a.seq LIMIT 16
