# Performance results: 50,000-node document

Targets come from requirements 15.1, 15.2 and 15.4. They are defined for the Reference_Machine
(8-core CPU, 16 GB RAM, GPU with Vulkan, Metal or DX12). Every number below was measured on a
**development machine, not the Reference_Machine**, so GPU-dependent targets are marked
accordingly and must be re-run there for the final checkpoint (task 16).

## How to reproduce

```
cargo bench -p stratum-core --bench canvas_50k
cargo run --release -p stratum-render --example perf_harness                 # with GPU
cargo run --release -p stratum-render --example perf_harness -- --no-gpu     # document only
```

- `crates/stratum-core/benches/canvas_50k.rs`: `criterion` benchmarks for viewport cull and hit test.
- `crates/stratum-render/examples/perf_harness.rs`: open time, first frame, pan frame time
  (600 frames at zoom 1 and zoom 0.25, 1920x1080) and RSS. Each frame is cull, snapshot, vello
  draw and `read_pixels`. The readback forces the GPU to finish, which is stricter than a swap-chain present.
- `crates/stratum-core/src/synthetic.rs`: the generated document (100 frames holding 499 shapes each).
  The harness generates it in a child process so the generator's memory does not count.

## Test machine

Windows x86_64, 8 logical CPUs, Intel UHD Graphics (integrated, Vulkan), release build.

## Results

| Req | Target | Measured | Status |
| --- | --- | --- | --- |
| 15.1 | >= 60 fps pan | Zoom 1: mean 17.74 ms (56 fps), p99 22.4 ms. Zoom 0.25: mean 18.40 ms (54 fps), p99 24.4 ms. CPU side (cull + snapshot) only: 0.10 ms mean at zoom 1, 1.51 ms at zoom 0.25 | **Not met on this machine; needs Reference_Machine.** CPU work is about 1% to 11% of the 16.7 ms budget. Frame time here is dominated by draw plus synchronous readback on an integrated GPU. |
| 15.2 | RSS < 350 MB | Document only (`--no-gpu`): 30 MB after open, 33 MB max during pan. With GPU stack: 316 MB right after GPU init, 663 MB after open and first frame, 675 MB max during pan | Document data: met. **Total process with vello/Intel driver: not met on this machine; needs Reference_Machine.** |
| 15.4 | First frame <= 3 s after open | Open 159 to 213 ms. First frame (open, cull, draw, readback): 283 ms. GPU init is separate: 2.1 s | Met on this machine. The 2.1 s adapter and shader setup happens at app start, not at document open. |

### criterion (stratum-core, 50,000 nodes, median of the reported range)

| Benchmark | Time |
| --- | --- |
| `SpatialIndex::query_rect`, 1920x1080 at zoom 100% (about 260 nodes) | 7.0 us |
| `PagedScene::cull` (query plus draw-order sort), same view | 18.4 us |
| `SpatialIndex::query_rect`, 19200x10800 world area (about 3,400 nodes) | 376 us |
| `PagedScene::cull`, same view | 2.36 ms |
| `SceneGraph::hit_test` | 664 ns |
| `PagedScene::hit_test` | 340 ns |

## Findings

1. **Memory: the document is not the problem, the GPU stack is.** The compact table, index and cache
   cost about 25 MB. The process total is dominated by the wgpu/vello/driver allocations (about 307 MB
   at GPU init, about 350 MB more at the first draw on this integrated GPU). Whether this stays under
   350 MB depends on the driver, so it must be checked on the Reference_Machine. If it does not, the
   candidates are smaller vello buffers or a smaller target.
2. **Cache smaller than the visible set.** `DEFAULT_CACHE_CAPACITY` is 2048 nodes, but a view at zoom 0.25
   shows about 3,400 on average (up to 4,000). The LRU thrashes there, so many nodes are drawn as grey
   placeholders (900,307 placeholder draws over 600 frames in the GPU run). At zoom 1 (about 260 visible)
   the cache is large enough, apart from the cold start. Raising the capacity to a few times the visible
   count, or sizing it from the visible set, would fix this. This is not changed here (task 15.1 scope).
3. **Zoomed-out cull cost.** The sort by draw order makes `PagedScene::cull` 6x slower than the raw
   index query at about 3,400 nodes (2.4 ms vs 0.38 ms). Still within budget.
4. The pan harness runs frames back to back with no pacing, so the loader thread has less time to fill
   the cache per frame than in a real 60 fps loop. Placeholder counts are therefore pessimistic.
5. RSS is sampled every 30 frames, so "max" is the maximum sample, not a true peak.

## To verify on the Reference_Machine

- 15.1: rerun `perf_harness` with GPU. Pass if the mean frame time is at most 16.7 ms.
- 15.2: same run. Pass if the maximum RSS is under 350 MB.
- 15.4: same run. Pass if "first frame complete" is under 3,000 ms after open began.
