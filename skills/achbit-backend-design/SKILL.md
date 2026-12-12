---
name: Backend Design
description: Design and review backend data access, caching, background work and resource cleanup for responsive reads, bounded resource use and recoverable operations.
---

# Backend design

Start with a concrete read, write or background operation. Identify its consumer, the authoritative state, access rules and what counts as success. Describe the expected workload and what must survive interruption. Use the target project's constraints to compare approaches on correctness, latency, resource use and operating cost. For a new design, state the assumptions that would change the choice. For an existing system, trace the relevant path first.

## Backend pattern lookup

Use these terms to locate related code, documentation and measurements. Choose the rows that address the observed workload or failure.

| Pattern and search terms | When it helps | What to check |
| --- | --- | --- |
| Keyset pagination · 游标分页 / seek / watermark | Traverse a changing collection in a stable order with a unique tie-breaker. | Specify live or snapshot semantics. Follow continuation across inserts, deletes, gaps and changed filters. |
| Projection · 投影 / covering index · 覆盖索引 / N+1 | Summaries need fewer fields than full records, or repeated lookups dominate a request. | Compare rows visited, round trips, write costs, maintenance and initial upgrade time. |
| Range read · 范围读取 / streaming · 流式读取 / backpressure · 背压 | Consumers need a portion of a resource or can process it progressively. | Measure bytes read and decoded. Test a slow reader, partial output, cancellation and a version change. |
| Cache-aside · 旁路缓存 / invalidation · 失效 | Expensive results recur and the permitted staleness is known. | Match scope, inputs and revision. Recheck access, bound retained memory and test a late fill after invalidation. |
| Singleflight · 合并并发请求 / shared subscription · 共享订阅 | Callers can share equivalent work. | Cancel one caller while another still needs the result. Keep each caller's authorization and side effects distinct. |
| Contention · 锁竞争 / critical section · 临界区 / worker pool | Shared capacity or serialization delays unrelated work. | Separate queue time from execution. If preparation runs outside a lock, revalidate before publication. |
| Deadline · 截止时间 / retry budget · 重试预算 / exponential backoff and jitter | Transient failures may recover within a useful time window. | Propagate the remaining budget. Distinguish stalled transfers from slow progress. Reconcile ambiguous write outcomes before retry. |
| Transaction · 事务 / idempotency · 幂等 / rollback · 回滚 | Related changes share a commit boundary or a request can be repeated. | Check the operation identity and receipt after a lost response or interrupted handoff. |
| Readiness · 就绪 / lazy initialization · 延迟初始化 / cold start · 冷启动 | Some work can safely wait until a capability is needed. | Test the first write, subsequent read and next action with a slow but valid dependency. |
| Observability · 可观测性 / tracing · 链路追踪 / tail latency · 尾延迟 | Work spans stages, processes or owners. | Correlate the request with queue time, I/O, CPU, peak memory, first usable result and final cleanup. |

## Match the contract to the access pattern

For small, bounded inputs a complete read can be simplest. For growing inputs, compare traversal, direct seek and incremental delivery against the consumer's actual navigation. For example, a history view may need a stable starting position, older pages and new arrivals. A document reader may need page addresses, shared metadata and versioned byte ranges. The format determines which portions can be decoded independently.

Keep the requested result size fixed as total data grows. Follow lookup, decoding, copies and transfer. Measure what it costs to return an unchanged result too. For subscriptions or incremental reads, define gap recovery, deletions, duplicate delivery and expired cursors. Bind continuation to the query and validate access on each read.

## Model concurrency and recovery

Specify how the consumer distinguishes pending, empty, complete and failed results. For writes, name the point at which the operation is accepted, committed and visible. When a caller loses contact, decide how to recover the outcome using evidence from the owner. If a job must outlive its caller, define how to resume, observe or cancel it.

Choose capacity limits from object sizes, service time and available headroom. Consider a large item alongside concurrent misses. Define how producers respond to a slow consumer, which operations share work and when the last subscriber releases it. For scheduled maintenance, measure both the longest foreground pause and the total work.

Track ownership through acquisition, transfer, publication and cleanup. Distinguish authoritative records, rebuildable indexes, reusable caches and disposable files. Release resources after their last user. For an interrupted handoff, consult the recorded owner before reclaiming work. Make cleanup safe to retry and report its outcome separately from the original operation.

## Verify the whole workflow

For startup, identify what the first usable operation needs. Defer a dependency when its consumers can represent incomplete readiness and recover from failure. Compare fresh and existing state through the first operation, its visible result and a follow-up. Check whether deferred work still occupies a lock, worker or connection needed by foreground requests. Exercise explicit configuration changes separately from optional initialization.

Replay comparable workloads and report relevant measurements with sample counts and cold or warm conditions. Check a failure that could change the design, such as a concurrent edit, lost acknowledgement or restart. Verify the final state and remaining resource owners. If evidence is incomplete, state the assumption, tradeoff and smallest observation that could resolve it.

For worked examples, see [API pagination](https://google.aip.dev/158), [query planning in SQLite](https://www.sqlite.org/queryplanner.html) and [timeouts, retries and jitter](https://aws.amazon.com/builders-library/timeouts-retries-and-backoff-with-jitter/).
