-- The current configurations and live executions that still need this registration.
-- Completed attempts own their registration snapshot and remain available for review.
SELECT json_object('kind','member','projectId',p.project_id,'projectName',p.title,
                   'id',m.id,'name',m.data->>'$.name')
FROM collab_members m JOIN projects p ON p.project_id=m.project
WHERE m.data->>'$.registrationId'=?1 AND coalesce(m.data->>'$.lifecycle','active')!='retired'
UNION ALL
SELECT json_object('kind','team','projectId',p.project_id,'projectName',p.title,
                   'id',m.value->>'$.key','name',m.value->>'$.name')
FROM collab_team_defaults d JOIN projects p ON p.project_id=d.project, json_each(d.data,'$.members') m
WHERE m.value->>'$.registrationId'=?1
UNION ALL
SELECT json_object('kind','template','templateId',t.id,'templateName',t.data->>'$.name',
                   'id',m.value->>'$.id','name',m.value->>'$.name')
FROM collab_templates t, json_each(t.data,'$.members') m WHERE m.value->>'$.registrationId'=?1
UNION ALL
SELECT json_object('kind','attempt','projectId',p.project_id,'projectName',p.title,
                   'sessionId',s.session_id,'sessionName',s.title,'taskId',t.id,'id',a.id,'name',t.data->>'$.title')
FROM collab_attempts a JOIN collab_tasks t ON t.project=a.project AND t.id=a.task
JOIN projects p ON p.project_id=a.project
LEFT JOIN session_catalog s ON s.session_id=t.data->>'$.ownerSessionId'
WHERE a.data->>'$.registration.id'=?1 AND
  (a.status IN ('queued','running','waiting') OR
   (a.status IN ('failed','cancelled') AND
    (instr(a.data->>'$.result','external_agent_cleanup_unconfirmed:')>0 OR
     instr(a.data->>'$.result','external_agent_cleanup_failed:')>0 OR
     instr(a.data->>'$.result','external_agent_guardian_wait:')>0 OR
     a.data->>'$.result'='Host restarted before the external driver recorded an outcome')))
