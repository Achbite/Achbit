-- For delivery d of event e, use the original submission time. An ordinary
-- same-tag draft may clear its routing review after the attempt succeeds.
SELECT a.data->>'$.review.status'
FROM collab_attempts a
JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
WHERE e.type='message.sent' AND e.payload->>'$.tags'='["direct-result"]'
  AND a.project=e.project AND a.task=e.task AND a.id=e.attempt
  AND t.member=d.sender AND t.data->>'$.deliverTo'=d.recipient
  AND coalesce((SELECT h.data->>'$.submissionSequence' FROM collab_message_reviews h
                WHERE h.project=e.project AND h.id=e.payload->>'$.messageId'), e.seq)
      > (SELECT max(done.seq) FROM collab_events done WHERE done.project=e.project
         AND done.task=e.task AND done.attempt=e.attempt AND done.type='attempt.succeeded')
