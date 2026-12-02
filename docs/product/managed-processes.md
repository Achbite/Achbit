# Managed commands and dependency waiting

Shell, PowerShell, managed commands, long-running tasks, dependency waiting, and cancellation.

## Choose execution and waiting

When a task includes `process`, a normal `bash`, `powershell` or container create/exec call keeps its native result if it finishes within the foreground window (currently two seconds). Longer commands continue as the **same execution** and return `output.job` with the current run's job ID. Without the process component, the call waits for the command, cancellation or its timeout and returns the result directly.

Ordinary Shell calls manage long commands automatically; the model does not need to predict duration or poll for completion. For an explicitly background task, use `process` with `action: start`, the available `tool`, and that tool's exact `input`. Choose `workspace` on the outer call. Example: `{"action":"start","tool":"bash","input":{"command":"make build"}}`. Container create and exec are supported when the containers capability is available. A create job completes when its result contains the prepared container; that is different from the container's lifetime. Installed MCP and CLI plugin tools can also start explicitly in the background. The available targets come from the current tool catalog; each job keeps the binding captured at admission while later requests receive catalog updates. Plugin results retain their original content and structured fields.

Each run admits up to four active managed jobs. A full run returns `managed_process_capacity_exceeded` before starting another execution. Completion releases the slot; another Session has its own limit.

Continue independent work. Terminal results arrive automatically with bounded output and log references; no status or output-collection call is required. If independent work is exhausted, the Loop waits on events without timed model reviews and resumes to consume the result before settling the run. For an explicit dependency wait, call `{"action":"wait","jobId":"<returned jobId>"}`. The call accepts a dependency barrier; final state and output arrive through process updates. The Loop suspends without model polling and resumes on completion, failure, cancellation or new user input. `session` wait also observes active managed commands. A terminal process event also wakes `agent.wait`, so the parent can consume a finished command while its child agent continues. Sending a final answer while a job is active does not settle the run.

Submit independent Shell commands and file operations together: commands overlap neighboring read or mutation groups, and a managed receipt never discards later calls. File reads/writes/edits still return their actual results; read/write phase boundaries and same-target mutation ordering remain. A process.wait in a batch takes effect after the other submitted calls have returned. When a later action really requires a command's output (for example reading a newly built artifact), issue it after consuming that command's terminal result, not in the independent batch. Historical dependencyPending entries describe calls skipped by older runtimes; they are not live queues.

## One review after prolonged dependency waiting

Shell and container progress stays available in the activity view and execution logs while the model works on something else. The model receives the start receipt, actual tool results, errors and terminal job results. Requesting `status` explicitly also returns the current output.

The first explicit process.wait without a deadline offers one review after 120 seconds of waiting. Automatic collection after an assistant answer has no such timer. A wait with `waitSeconds` uses the chosen deadline instead. When the deadline arrives, Session first checks for completion and new input. If the dependency is still pending, the same Loop receives the active job handle and bounded output tails. Terminal notifications and explicit status calls give the command result or error. Wait identifiers, scheduling timestamps and internal execution records stay in the journal. The model can continue waiting, inspect the job, cancel it, or do other work.

Waiting again without a deadline continues on events after the one review. An explicit subsequent deadline offers another decision at the chosen time. A wait deadline leaves the command running. The execution tool’s optional `timeout` limits the lifetime of the command itself.

## Diagnose and recover

The command outcome, scratch cleanup, and delivery to the main model are separate facts. A Host command can exit zero and still have failed cleanup; a saved file does not prove the outer command exited. A terminal job stays **pending delivery** until a completed main Provider turn acknowledges a request containing that exact job revision. Building context, polling status, a failed transport, and an approval-review turn are not acknowledgements. A human approval can delay the next eligible request without changing command duration.

Short Kernel control requests have a 15-second deadline (Host environment: `ACHBIT_KERNEL_CONTROL_TIMEOUT_MS`, 1–120000 ms). A long-poll read additionally allows its declared wait. After a timeout, Session probes Host identity once for up to 1.5 seconds; failure of both requests means unresponsive, not necessarily crashed. These deadlines do not cut off executing commands or Provider streams.

If the control channel stops responding, the run can fail while resource release remains unconfirmed. **Retry cleanup** addresses the original run and does not replay its command. Only a matching release receipt permits settlement. If neither the old Host nor persisted evidence can confirm cleanup, the UI must not claim that the resource was released.

Use concrete evidence. Network failure, proxy configuration, missing credentials, a locked resource, a command waiting for stdin, or a lost executor can require different treatment. The runtime does not infer CPU health or network progress from output silence. Read bounded fullOutput logs instead of rerunning a command for more output.

Within existing task authorization, cancel the job, repair the environment or restart the shell command as needed. `{"action":"cancel","jobId":"<returned jobId>"}` targets that execution. Recheck partial effects before repeating a mutation. Ask only for genuinely missing information or a material choice; routine recovery needs no additional confirmation.

In the conversation, a running Shell has a small indicator beside its collapsed tool-group chevron. If the run is actually waiting on that command, its status appears above the message input instead. Open **Show output** there to inspect the command and captured output without scrolling back. When several commands are awaited, select the one to inspect or stop. On resumption, still-running commands return to their original groups; terminal commands have no running indicator.

Use **Stop command** for one execution; use the task’s **Stop** to cancel the run. For a container command, a stopped Docker client is not proof that the command inside the container stopped. Read the terminal job result. If cleanup failed, the result retains the error and the output already captured; do not treat it as a confirmed stop or rerun the command blindly. Cancelling an `exec` never authorizes stopping the whole existing container.

A temporary container created by the run is a separate resource: the create job can finish while the container is still running. Run cleanup owns its removal. After a Host restart, neither a completed create job nor the old Host’s exit proves removal. The same check applies to direct `container create` and to `process.start` wrapping it; missing evidence leaves release unconfirmed.

MCP tool calls wait for their response, cancellation or server exit. The transport keeps its control/write deadlines and can handle directory updates or other calls while one tool is running. Cancelling an MCP execution reclaims its shared server instance and reports failure to other calls using that instance. A cleanup failure remains an error rather than a confirmed cancellation.
