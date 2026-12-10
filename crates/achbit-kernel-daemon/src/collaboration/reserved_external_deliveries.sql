-- The wire owns an offered input. A queued checkpoint owns its matched reply
-- from reservation until delivery, even while another job for the member is running.
SELECT i.project, i.delivery, i.attempt
FROM collab_external_inputs i
LEFT JOIN collab_attempts a ON a.project=i.project AND a.task=i.wake_task AND a.id=i.attempt
WHERE i.attempt IS NOT NULL AND (i.state='offered' OR
    (i.state='scheduled' AND a.status IN ('queued','running','waiting') AND json_type(a.data,'$.checkpoint')='text'))
