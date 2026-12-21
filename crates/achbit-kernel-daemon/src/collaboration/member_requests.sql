-- Request IDs are scoped to the already-authorized member session and run.
WITH events AS (
    SELECT sequence,event_type,occurred_at,json_extract(payload_json,'$.providerRequestId') AS id
    FROM journal.session_events WHERE session_id=?1 AND run_id=?2
      AND event_type IN ('context.composed','provider.turn.settled')
      AND (?3 IS NULL OR json_extract(payload_json,'$.providerRequestId')=?3)
), ids AS (
    SELECT id,min(sequence) AS seq,min(occurred_at) AS at,
           max(CASE WHEN event_type='context.composed' THEN sequence END) AS composed,
           max(CASE WHEN event_type='provider.turn.settled' THEN sequence END) AS settled
    FROM events WHERE typeof(id)='text' GROUP BY id HAVING min(sequence)<?4 ORDER BY seq DESC LIMIT ?5
), runtime AS (
    SELECT payload_json FROM journal.session_events WHERE session_id=?1 AND run_id=?2 AND event_type='run.started' ORDER BY sequence LIMIT 1
), facts AS (
    SELECT ids.*,c.payload_json AS context,t.payload_json AS result,
        coalesce(json_extract(c.payload_json,'$.purpose'),json_extract(t.payload_json,'$.purpose')) AS purpose
    FROM ids LEFT JOIN journal.session_events c ON c.session_id=?1 AND c.run_id=?2 AND c.sequence=ids.composed
             LEFT JOIN journal.session_events t ON t.session_id=?1 AND t.run_id=?2 AND t.sequence=ids.settled
), joined AS (
    SELECT facts.*, CASE WHEN purpose='approvalReview' THEN
        coalesce(json_extract(runtime.payload_json,'$.runtimeSnapshot.approvalReviewer'),json_extract(runtime.payload_json,'$.runtimeSnapshot.provider'))
        ELSE json_extract(runtime.payload_json,'$.runtimeSnapshot.provider') END AS provider FROM facts LEFT JOIN runtime ON true
)
SELECT json_object('id',id,'sequence',seq,'createdAt',at,'purpose',purpose,'compositionSequence',composed,
    'outcome',coalesce(json_extract(result,'$.outcome'),'awaitingSettlement'),'model',json_extract(provider,'$.model'),
    'profileId',json_extract(provider,'$.profileId'),'apiSurface',json_extract(provider,'$.apiSurface'),
    'providerRuntimeRef',coalesce(json_extract(result,'$.providerRuntimeRef'),json_extract(provider,'$.providerRuntimeRef')),
    'inputCount',CASE WHEN json_type(context,'$.messages')='object'
        THEN json_extract(context,'$.messages.take')+json_array_length(context,'$.messages.suffix')
        ELSE json_array_length(context,'$.messages') END,'errorCode',json_extract(result,'$.error.code'),'errorMessage',substr(json_extract(result,'$.error.message'),1,2048),
    'toolCallIds',json(coalesce(json_extract(result,'$.orderedCallIds'),
         (SELECT json_group_array(json_extract(value,'$.callId')) FROM json_each(result,'$.toolCallInputs') WHERE json_type(value,'$.callId')='text'),'[]')))
FROM joined ORDER BY seq DESC
