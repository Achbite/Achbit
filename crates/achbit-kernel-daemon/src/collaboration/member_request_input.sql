WITH selected AS (
    SELECT m.value AS item,e.payload_json AS receipt FROM journal.session_events e, json_each(CASE WHEN json_type(e.payload_json,'$.messages')='object'
            THEN achbit_context(e.payload_json,e.sequence,(SELECT b.payload_json FROM journal.session_events b
              WHERE b.session_id=e.session_id AND b.sequence=json_extract(e.payload_json,'$.messages.baseV1') AND b.event_type='context.composed'))
            ELSE e.payload_json END,'$.messages') m
    WHERE e.session_id=?1 AND e.run_id=?2 AND e.sequence=?3 AND e.event_type='context.composed' AND m.key=?4
)
SELECT json_object('content',CASE WHEN json_extract(receipt,'$.purpose')='approvalReview' THEN
    CASE WHEN ?4=0 AND json_extract(item,'$.role')='system' THEN json_extract(receipt,'$.reviewInput.instructions')
         WHEN ?4=1 AND json_extract(item,'$.role')='user' THEN
             CASE WHEN json_valid(json_extract(receipt,'$.reviewInput.content')) THEN
                 coalesce(json_extract(json_extract(receipt,'$.reviewInput.content'),'$.packet')||'',json_extract(receipt,'$.reviewInput.content'))
             ELSE json_extract(receipt,'$.reviewInput.content') END
         WHEN ?4>=2 AND json_valid(json_extract(receipt,'$.reviewInput.content')) THEN
             CASE WHEN json_extract(json_extract(receipt,'$.reviewInput.content'),'$.evidenceMessages['||(?4-2)||'].role')=json_extract(item,'$.role')
                 THEN json_extract(json_extract(receipt,'$.reviewInput.content'),'$.evidenceMessages['||(?4-2)||'].content') END
    END
ELSE coalesce(
    (SELECT json_extract(a.value,'$.message.content') FROM journal.session_events e,json_each(e.payload_json,'$.modelView.additions') a
     WHERE e.session_id=?1 AND e.sequence<=?3 AND e.event_type='context.composed'
       AND e.sequence>coalesce((SELECT json_extract(reset.payload_json,'$.contextStart.historyThroughSequence')
           FROM journal.session_events reset WHERE reset.session_id=?1 AND reset.sequence<=?3 AND reset.event_type='run.started'
           AND json_type(reset.payload_json,'$.contextStart.historyThroughSequence')='integer' ORDER BY reset.sequence DESC LIMIT 1),-1)
       AND json_extract(a.value,'$.contributionId')=json_extract(item,'$.contributionId')
       AND json_extract(a.value,'$.message.role')=json_extract(item,'$.role')
     ORDER BY e.sequence DESC LIMIT 1),
    (SELECT json_extract(i.value,'$.text') FROM journal.session_events e,json_each(e.payload_json,'$.runtimeSnapshot.instructions') i
     WHERE e.session_id=?1 AND e.run_id=?2 AND e.event_type='run.started'
       AND json_extract(i.value,'$.id') IN ('achbit.coding-agent','achbit.user-system-prompt')
       AND 'instruction:'||json_extract(i.value,'$.id')=json_extract(item,'$.contributionId') AND json_extract(item,'$.role')='system' LIMIT 1)
) END) FROM selected
