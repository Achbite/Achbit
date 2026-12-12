---
name: Backend Design
description: Design and review backend data access, caching, background work and resource cleanup for responsive reads, bounded resource use and recoverable operations.
---

# Backend design

Design the read, write or background operation around the user's next useful result. Name the consumer, the owner of the authoritative data, how much data exists and how much this operation needs. Start with the project's existing API, storage and execution model. Choose additional infrastructure when a measured constraint warrants its operating cost.

## Backend pattern lookup

Search the code and traces for the terms relevant to the observed cost. Start with the smallest change that removes measured work.

| Pattern and search terms | When to use it | Counterexample to check |
| --- | --- | --- |
| Keyset pagination · 游标分页 / seek / watermark | Traverse a bounded window in a stable order with a unique tie-breaker. | Concurrent inserts, gaps, deleted rows and moving filters must leave both directions reachable. |
| Projection · 投影 / covering index · 覆盖索引 / N+1 | Read summary fields directly and batch repeated lookups in one request. Inspect the query plan and rows visited. | Returning one page can still scan the full history. Count index maintenance and first upgrade cost. |
| Range read · 范围读取 / streaming · 流式读取 / backpressure · 背压 | Fetch needed byte ranges or produce bounded chunks at consumer speed. | Index and format dependencies, a slow reader, cancellation and partial output can change correctness. |
| Cache-aside · 旁路缓存 / invalidation · 失效 | Reuse expensive reads keyed by object, revision, scope and authorization. | A stale response must not replace a newer value. Measure retained bytes and verify eviction. |
| Singleflight · 合并并发请求 / shared subscription · 共享订阅 | Collapse overlapping work with equal inputs and lifetimes. | One subscriber exits while another still needs the result. Separate activation side effects. |
| Contention · 锁竞争 / critical section · 临界区 / worker pool | Measure queue time separately from execution. Move slow external work outside shared locks when publication can be revalidated. | Competing edits, stale results, cancellation and rollback after preparation. |
| Deadline · 截止时间 / retry budget · 重试预算 / exponential backoff and jitter | Bound nested calls by the remaining operation budget. Retry transient failures with bounded spacing. | An effect may have committed before the response was lost. Check idempotency and reconcile its receipt first. |
| Transaction · 事务 / idempotency · 幂等 / rollback · 回滚 | Publish related changes atomically and bind retries to one operation identity. | Crash between acquisition, publication and release. Retry cleanup without repeating the effect. |
| Readiness · 就绪 / lazy initialization · 延迟初始化 / cold start · 冷启动 | Split required prerequisites from optional background work. | Measure first read, first write and second action under a slow but valid dependency. |
| Observability · 可观测性 / tracing · 链路追踪 / tail latency · 尾延迟 | Correlate a request with queue, I/O, CPU, memory, first useful result and cleanup. | Averages hide long tails. Report sample count, cold and warm conditions, and errors separately. |

See [API pagination](https://google.aip.dev/158), [SQLite query planning](https://www.sqlite.org/queryplanner.html) and [timeouts, retries and jitter](https://aws.amazon.com/builders-library/timeouts-retries-and-backoff-with-jitter/) for the corresponding tradeoffs.

## Shape the contract around access

Separate list summaries, item details, large content and changes when their access patterns differ. Select fields and apply filters and limits at the data source. Give a growing collection a stable, unique order, a bounded page and an explicit continuation. Specify whether pages follow live changes or share a snapshot. Scope cursors to the query and recheck access on every read. For incremental consumers, define deletions, repeat delivery and how to resume after a revision gap or an expired token.

Use ordered cursors for traversal, a seekable address for a known page or offset, and a stream for a producer that can emit useful results progressively. Bind requests to their initiating object and revision. Give the consumer distinct representations for empty, pending, failed and complete. Preserve the meaning of accepted, committed and delivered wherever a write crosses those boundaries.

**Check the direction of a read.** For a newest-first view, specify how the initial tail, older pages and arriving changes meet. Make the continuation depend on the query and its results. A gap in identifiers can be legitimate. On an unchanged response measure the work needed to decide that nothing changed.

## Bound the work behind a response

Hold the requested window fixed while increasing the total data. Follow rows and bytes through lookup, decoding, copies, serialization and delivery. Examine the query plan and actual work where scans or repeated joins grow. Match the index to the filter and order, and batch related reads for the current window. Keep exact counts and full reconstruction off the first useful path when the task can proceed without them. For sequential access compare a sliding window with repeated scans. For random jumps, measure a direct seek. For batched maintenance, check the longest foreground pause as well as the amortized cost. Record the remaining growth and the write or storage cost of any new index.

For a large document, distinguish page addresses from byte ranges. Let the reader seek or request validated ranges for a specific resource version when the format and transport support it. Check the bytes actually read, transferred and decoded before the first page and a distant page. Budget high-resolution surfaces by decoded size. Account separately for document-wide metadata and shared resources. Consider server-rendered pages or tiles only if the simpler path misses a real target, preserving text, links and access checks.

## Reuse work with explicit ownership and cost

Reuse expensive results when the same work recurs. Key a result by its owner, inputs and data version. Check current access before returning a hit. Give expiry, invalidation and capacity separate rules. Choose entry, byte or time limits from object sizes, reuse cost and available headroom. Measure a large entry alongside several concurrent misses. Coalesce equivalent in-flight reads where useful. One departing reader can release its wait while other readers still need the result. Publish a late result only to the revision that produced it.

## Keep foreground work responsive

Identify the dependencies required for the first usable operation. Start optional services and prefetch independently, expose their readiness or failure and keep explicit configuration changes accountable. Move blocking I/O off shared event loops and keep unrelated work outside long locks or transactions. Where background jobs compete with foreground reads, bound concurrent work, queued bytes or tasks and retry load. Specify how a slow consumer applies backpressure and how obsolete work stops.

Choose an idle deadline for stalled streams and an overall deadline when the entire operation has a time budget. Retry recoverable failures within that budget. If a side effect may already have occurred, retain its operation identity and reconcile the owner's receipt before re-executing it. A job that must outlive its caller needs a durable identity, observable status and a restart or cancellation outcome.

**Budget the first usable workflow.** Trace a cold open through the first write, the resulting read and the next operation. Compare an existing store with a fresh one. Record where startup work moves, which locks and workers it holds and which other actions wait. A valid but slow optional service should leave unrelated work usable. Check explicit configuration separately.

## Reclaim resources at their owner

Distinguish authoritative records, rebuildable indexes, disposable caches and task-owned temporary files. Track who can still use an artifact and when a verified output becomes durable. On completion or cancellation, stop owned workers, close handles and release scratch data after its last user. For work that survives crashes, make interrupted publication and cleanup recognizable and safe to retry. Treat an expired lease or an old timestamp as a reason to check ownership. Clean abandoned work in bounded batches under storage pressure or on recovery. Protect live users, other owners and database recovery files. Record failed cleanup independently of the original operation's result.

**Keep ownership through failure.** Resolve fallible prerequisites before acquiring resources when possible. Between acquisition and publication, identify the rollback for each failure. After a transfer, use the recorded handoff and release evidence to determine which attempt still owns work. Test a failed transfer as well as a successful one.

## Prove the improvement and identify the remaining gap

Replay the same operation against comparable input and runtime conditions. Distinguish a cold start from a warm revisit. Measure the first useful result at the consumer and the stages that could explain it, including queue or lock waits, rows scanned, bytes transferred, peak memory or temporary disk where relevant. Give sample counts and use tail percentiles only when meaningful. Check the boundary the change affects, such as a concurrent write, slow reader, late reply, cancellation or restart. Verify both the result and the resources still owned afterwards.

When evidence runs out, record the entry point, the cost or behavior already observed, the missing evidence and the smallest test that would settle the question. Describe the tradeoff before changing an API, a durability guarantee or the user's data retention policy. Keep workload-specific thresholds and historical measurements in the project record.
