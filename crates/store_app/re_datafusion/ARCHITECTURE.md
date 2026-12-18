# `re_datafusion` streaming dataset-query architecture

A dataset query can return more data than fits in memory — hundreds of segments per partition, tens of thousands of chunks per segment — while the consumer only needs to stream the result incrementally as `RecordBatch`es.
The streaming query path bounds the per-partition working set by emitting batches as the source chunks become safe to release, rather than materialising the full result set before yielding.

Incremental emit is constrained by rerun's **latest-at** semantics: the value of entity `/a` at time `T` is the most recent chunk for `/a` with `time_min <= T`.
A row at time `T` cannot be emitted until every chunk that could affect it has arrived.
The **safe horizon** is the largest `T` such that every chunk with `time_min <= T` is known to have been received.

## Top-level dataflow

Per DataFusion partition, one owned stream tree (`pipeline/`):

```text
chunk_infos (known up front, per partition)
   │
   ▼
1. Fetch plan (plan.rs, on the shared fetch_plan.rs packing core):
   pack chunks across segments into ~8 MiB requests, ordered by
   [global segment order, time_min within segment]; static and
   null-start rows first within a segment. Per-row metadata
   (chunk id, segment, cursor key, estimated decoded bytes) is
   derived once. Immutable, shared.
   │
   ▼
2. Fetch executor (executor.rs) — stream::iter(batches)
   → issuance-window acquire → spawn fetch+decode on the IO runtime
   → buffered(N)
   N concurrent requests; gRPC and the direct-URL path (with its
   process-global semaphore) live in chunk_fetcher/.
   │
   ▼
3. Router (driver.rs) — deliveries match the plan by exact ChunkId;
   each chunk inserts into its segment's in-memory ChunkStore
   (config ALL_DISABLED). Successor segments insert concurrently
   while the head emits.
   │
   ▼
4. Head-of-line emit (driver.rs, emitter.rs, segment_store.rs):
   only the segment at the front of the global order emits — rows in
   (processed, horizon] via a fresh QueryHandle per cycle, or straight
   from the chunk arrays (columnar/), then GC to the horizon with
   carry-forward protection.
   │
   ▼
5. Bridge (bridge.rs) — one task on the process-global CPU runtime,
   one channel of RecordBatches to DataFusion, errors in-band.
```

The two decisions that make this simple:

1. **Issuance order = emission order.**
   The plan issues fetches in the same order the output stream emits rows, so the oldest outstanding fetch always belongs to the segment the consumer needs next.
2. **One flow-control knob.**
   The issuance window `W` bounds the estimated-decoded bytes that have been issued but not yet emitted or GC'd.
   With tiny segments, `W` spans many whole segments (deep cross-segment coalescing).
   With huge segments, the head streams larger-than-memory via horizon emit + GC while successor prefetch stays bounded.

## The watermark (safe horizon)

Because the plan is immutable and shared, each segment's horizon is a **plan cursor** (`segment.rs::PlanCursor`): a multiset of the segment's planned chunk keys.
Each delivery removes its key, and the horizon is the earliest outstanding `time_min` minus one (saturating at `TimeInt::MIN`).

- While a `PreTime` chunk (static, or a null `chunk_timeline_start`) is outstanding, the horizon is "nothing emittable" — rows never emit before the segment's static data has arrived.
- A complete segment reports horizon `MAX` and takes the final drain.
- The multiset is delivery-order independent, so swapping the executor's `buffered(N)` for `buffer_unordered(N)` is a one-line change if straggler variance ever justifies it.

Segments fall back to **BufferAll** mode (buffer the whole segment, emit once at completion) when incremental emit is unsound or impossible:

- `using_index_values` queries (the explicit value list overrides `filtered_index_range` inside `QueryHandle`),
- static-only queries,
- scans whose `chunk_timeline_start` values are not on the reader's index (the scan's `starts_eligible` verdict),
- and chunk-info that lacks the `chunk_timeline_start` column.

## The issuance window `W`

`window.rs` is a byte-denominated FIFO semaphore.
The executor acquires each batch's estimate before issuing; delivered chunks' shares move into per-segment ledgers; GC releases the removed chunks' estimates; segment completion, error and cancellation refund the residual via `Drop`.

- **Single-currency rule:** acquires and releases are both in *plan-estimate* bytes (`chunk_byte_size_uncompressed`, falling back to the compressed size).
  Permits can only be dropped, never minted, so the ledger cannot over-release.
- **Forward progress** comes from the front, not from FIFO fairness.
  Bytes are released only by emitting, so a segment that needs more of `W` than is free could wait on bytes only it can free.
  The one batch the driver is blocked on therefore never waits (`DeliveryFront` + `IssuanceWindow::acquire_priority`); bytes it takes past what the window held are an overdraft, repaid from returning permits before any parked waiter is funded.
- Once the last batch that could carry a segment has been delivered, the segment is retired if complete, and the query fails if it is under-delivered.

Knobs: `RERUN_DATAFRAME_WINDOW_BYTES` (`W`, default 512 MiB) and `RERUN_DATAFRAME_FETCH_CONCURRENCY` (`N`, default 24).

### Why there is no segment cap

The previous pipeline also capped how many segments could be open at once.
`W` replaces it: the packer gets `usize::MAX` as its `segment_limit`.

1. **Per-segment memory** is ~1.9 KiB per live segment state (`ChunkStore` + `QueryCache` + `QueryEngine` + the cloned `QueryExpression`).
   The peak is one batch's worth of segments — 2000 tiny segments do pack into a single 8 MiB batch — so ~4 MiB against a 512 MiB window.
   The figure scales with `QueryExpression` size, so a query carrying large `view_contents`, or per-segment `using_index_values`, moves it.
2. **Per-tick CPU** does not scale with the number of open segments: the plan is complete before any IO, the watermark is seeded once, and only the head segment emits or GCs.
3. **Liveness** is the front-of-plan priority rule above, not a count.

Any change that removes a flow-control mechanism should say which of memory, CPU, and liveness it gives up.

## Row emitters

`emitter.rs::SegmentRowEmitter` turns one segment's chunks into rows, in one of two ways.
Both keep the per-segment `ChunkStore`, its insert, and its GC; only emission differs.

- **`QueryHandle`** (default) resolves rows one at a time.
- **Columnar** (`RERUN_DATAFRAME_PIPELINE=v2-columnar`, `pipeline/columnar/`) builds each output column with one gather over the chunk arrays, which is faster.
  It covers only temporal queries without latest-at fill, index values, or filtered index values; other queries use `QueryHandle`.
  It applies only a `Clear` on a column's own entity and ignores recursive `Clear`s on ancestors, which are being deprecated ([RR-6224](https://linear.app/rerun/issue/RR-6224)).

Reimplementing the row rules is where the correctness risk of the columnar path lives.
`pipeline/reference.rs` answers it: a brute-force statement of the rules that the columnar path is checked against cell by cell, including on random segments.

## Ordering claim

`SegmentStreamExec` advertises per-partition ordering `[rerun_segment_id ASC, <sort_index> ASC]` plus `Partitioning::Hash([rerun_segment_id], n)` (`dataframe_query_common::segment_stream_plan_properties`, column indices resolved by name against the projected schema).
`ORDER BY segment_id[, time]` plans as a streaming merge instead of a materializing sort, and `PARTITION BY rerun_segment_id ORDER BY time` window functions run with bounded frame state.

**A violated claim is silently wrong, not slow** — sorted-mode operators do not validate their input.
The claim and head-of-line ordered emission are a matched pair: keep both or drop both.

## Carry-forward protection in GC

In `segment_store.rs::gc_up_to_horizon`, "drop chunks with `time_max < horizon`" is **wrong** under latest-at semantics: the chunk holding an entity's last value before the horizon must keep supplying it to rows past the horizon.
Two protections via `ChunkStore::gc` options:

- `protected_chunks` — union of `latest_at_relevant_chunks_for_all_components` over every entity, evaluated at the horizon (includes static chunks).
- `protected_time_ranges` — `(horizon+1, +inf]` on the filtered timeline.

## Threading model

The whole tree runs as one task on the **process-global CPU runtime** (`CpuRuntime`, one thread per core, `RERUN_SDK_NUM_CPUS` override — the IOx "one dedicated CPU executor per process" design).
Network calls are spawned onto the **IO runtime the table provider was built on** and awaited; the CPU runtime deliberately has no reactor.
Cancellation is structural: dropping the DataFusion stream aborts the tree task, which aborts in-flight fetches (`AbortOnDropHandle`) and refunds every window byte (`Drop`).

Process-wide network limits live in `runtime_limits.rs`: `RERUN_DIRECT_FETCH_MAX_CONCURRENCY` (default 128) and `RERUN_QUERY_DATASET_MAX_CONCURRENCY` (default 16).

## Non-goals (correctness rules — do not relax)

1. **Do not emit rows past the safe horizon.**
   A row past the horizon publishes carry-forward values as if final while later chunks are still in flight — silently wrong, not stale.
2. **Drop incomplete segments at end-of-stream, do not flush them.**
   Partial rows look complete (non-null) but contain carry-forward values whose source chunks never arrived.
   Fewer rows is a loud, recoverable failure; corrupted rows are not.
3. **The horizon must be monotone.**
   The plan cursor is monotone by construction; the shared emit path keeps a non-regression `debug_assert` because `QueryCache` reuse across emit cycles is only safe under monotonicity.

## Environment variables

| Variable | Default | Purpose |
|---|---|---|
| `RERUN_CHUNK_STRATEGY` | unset | `grpc` forces the gRPC fetch path |
| `RERUN_DATAFRAME_FETCH_CONCURRENCY` | `24` | Concurrent fetches `N` |
| `RERUN_DATAFRAME_PIPELINE` | unset | Row emitter: `v2` (same as unset) or `v2-columnar`; the removed `v1` warns and runs `v2`; anything else is an error |
| `RERUN_DATAFRAME_WINDOW_BYTES` | `512MiB` | Issuance window `W` |
| `RERUN_DIRECT_FETCH_MAX_CONCURRENCY` | `128` | Process-wide direct-URL fetch cap |
| `RERUN_QUERY_DATASET_MAX_CONCURRENCY` | `16` | Process-wide `query_dataset` stream cap |
| `RERUN_SDK_NUM_CPUS` | cores | CPU runtime width + target partitions |

The removed v1 pipeline's `RERUN_ADAPTIVE_SEGMENT_ADMISSION`, `RERUN_PIPELINE_BUDGET_*`, and `RERUN_SEGMENT_ADMISSION_CAP` variables have no effect and warn once when set.
