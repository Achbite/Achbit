-- Bind both ends of the consultation and a real intake in this very task.
-- The receipt can outlive a temporary introduction without opening a new route.
SELECT json_object('questionId',q.payload->>'$.messageId','questionAttemptId',q.attempt,
  'answerId',a.payload->>'$.messageId','answerAttemptId',a.attempt,'replyTo',a.payload->>'$.replyTo',
  'from',ret.sender,'to',ret.recipient,'deliveryId',ret.id,'receivedAttemptId',intake.attempt)
FROM collab_events q
JOIN collab_deliveries sent ON sent.project=q.project AND sent.seq=q.seq AND sent.sender=q.member
JOIN collab_deliveries ret ON ret.project=q.project AND ret.recipient=q.member AND ret.sender=sent.recipient AND ret.ack=1
JOIN collab_events a ON a.project=ret.project AND a.seq=ret.seq AND a.type='message.sent'
  AND a.payload->>'$.type'='answer' AND a.payload->>'$.replyTo'=q.payload->>'$.messageId'
JOIN collab_events intake ON intake.project=q.project AND intake.task=q.task AND intake.member=q.member
  AND intake.type IN ('message.external.accepted','message.acknowledged') AND intake.payload->>'$.deliveryId'=ret.id
JOIN collab_attempts owner ON owner.project=intake.project AND owner.task=q.task AND owner.id=intake.attempt
WHERE q.project=?1 AND q.task=?2 AND q.member=?3 AND q.type='message.sent' AND q.payload->>'$.type'='question'
  AND (?4 IS NULL OR q.payload->>'$.messageId'=?4) AND (?5 IS NULL OR ret.id=?5)
  AND (?6 IS NULL OR q.attempt=?6 OR intake.attempt=?6
    OR EXISTS(SELECT 1 FROM collab_attempts resume WHERE resume.project=q.project AND resume.task=q.task
      AND resume.id=?6 AND resume.data->>'$.acceptedReplyDeliveryId'=ret.id)
    OR EXISTS(SELECT 1 FROM collab_events ref WHERE ref.project=q.project AND ref.task=q.task AND ref.member=q.member
      AND ref.attempt=?6 AND ref.type='attempt.answer.referenced' AND ref.payload->>'$.deliveryId'=ret.id))
  AND NOT EXISTS(SELECT 1 FROM collab_withdrawals w WHERE w.project=q.project AND w.delivery IN (sent.id,ret.id))
ORDER BY a.seq DESC LIMIT 16
