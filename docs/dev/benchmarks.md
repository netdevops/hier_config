# Performance & Benchmarks: The 3.x to 4.0 Story

hier_config 4.0 introduces an arena-backed Rust core engine (`hier_config_core`)
exposed to Python through native PyO3 bindings. This replaced the 3.x
pure-Python tree implementation to eliminate the performance and scaling
bottlenecks that network automation pipelines encountered when processing
thousands of large configurations.

This document tells the 3.x to 4.0 performance improvement story: the
architectural bottlenecks of the pure-Python engine, the empirical benchmark
measurements across configuration sizes, the structural reality of the CPython
object allocation boundary, the iterative optimization passes that tuned the hot
paths, and the automated calibration-unit regression guardrails protecting these
gains in CI.

---

## Final-stack coverage-layer verification

The final coverage layer restores the reference's string-load, future/rollback,
scaling, render/dump, comparison and merge benchmarks. It does not claim a new
runtime speedup. These are local release-build timings on CPython 3.12.13 and
Rust 1.98.1, without PGO or a newly measured v3 baseline:

```bash
RUSTUP_TOOLCHAIN=1.98.1 uv run --no-sync maturin develop --release --locked
uv run --no-sync pytest -m benchmark -v -s
cargo +1.98.1 bench --locked --package hier_config_core --bench workflows --no-run
```

All 31 Python benchmarks, including the six plugin-based
`test_perf_benchmark.py` cases, passed in the final safe-loader run; the
Criterion harness compiled previously. The tables below retain the earlier
final-stack measurements. Ordinary times
are best-of-three, string-loader pairs alternate 30 samples, and scaling uses
seven samples. Calibrated tests use their existing three rounds of nine samples.
Numbers below retain the printed precision. They are not production throughput
guarantees or proof of CI calibration.

| Workload | Input / output size | Elapsed |
|---|---|---:|
| IOS full parse | 8,431 input lines | 0.0004 s |
| XR full parse | 10,008 input lines | 0.0007 s |
| IOS tuple fast load | 8,431 input lines | 0.0004 s |
| Existing tuple full/fast comparison | 8,431 input lines | 0.0004 / 0.0004 s |
| String full/fast comparison | 8,431 input lines | 0.000370 / 0.000357 s |
| Remediation, 50 modified interfaces | 8,431 input lines each | 0.0002 s |
| Remediation, all interfaces modified | 8,431 input lines each | 0.0004 s |
| Remediation, unrelated configs | 4,431 / 1,501 input lines | 0.0002 s |
| Future, 100 modified interfaces | 8,431 input lines | 0.0003 s |
| Rollback workflow, 100 modified interfaces | 8,431 input lines each | 0.0002 s |
| Future flat additions | 1,000 + 1,000 / 4,000 + 4,000 lines | 0.000114 / 0.000450 s |
| Sorted traversal | 7,423 nodes | 0.0003 s |
| Render lines | 7,423 output lines | 0.0002 s |
| Deep copy | 7,423 nodes | 0.0001 s |
| String render with exits | 8,428 output lines | 0.0002 s |
| Dump | 7,423 nodes | 0.0030 s |
| Unified diff | 8,431 input lines each; 300 output lines | 0.0001 s |
| Difference | 8,431 input lines each; 100 changed interfaces | 0.0001 s |
| Merge into empty tree | 8,431 input lines; 7,423 nodes | 0.0032 s |
| Calibrated deep copy | 3,631 input lines | 0.03 ms |
| Calibrated dump | 3,631 input lines | 1.25 ms |
| Calibrated fast load | 3,631 input lines | 0.16 ms |
| Calibrated iteration | 3,631 input lines | 0.11 ms |
| Calibrated parse | 3,631 input lines | 0.17 ms |
| Calibrated remediation | 3,631 / 3,791 input lines | 0.07 ms |

`test_perf_benchmark.py` uses the restored development-only
`pytest-benchmark` plugin (5.3.0, with `py-cpuinfo2` 10.1.1; both pure-Python
wheels). Its statistics come from the same full run:

| Plugin benchmark | Min | Median | Rounds |
|---|---:|---:|---:|
| Parse IOS 1k lines | 63.3 us | 65.7 us | 11,337 |
| Parse IOS 10k lines | 432.9 us | 451.7 us | 1,121 |
| Parse IOS 50k lines | 2,112.6 us | 2,416.0 us | 5 |
| Remediation 10k lines | 184.0 us | 189.3 us | 4,611 |
| Remediation 50k lines | 818.3 us | 848.9 us | 5 |
| Iteration 10k lines | 288.6 us | 304.4 us | 2,624 |

The existing tuple-loader 1.1x assertion remains unchanged, as do all other
existing thresholds, skips and xfails. The new string comparison also uses 1.1x.
At sub-millisecond scale the tuple assertion is timing-sensitive. The
experimental unsafe `PyUnicode_AsUTF8AndSize` / `borrowed_utf8` fast path was
rejected; tuple loading again uses safe PyO3 `cast_exact` / `to_str` with the
subclass fallback. Surrogate, subclass and invalid-item error assertions still
pass.

The inherited `unsafe` `generic_setattr` / `generic_new` dump helpers were also
removed, so the Python binding contains no `unsafe` code. `dump()` now assigns
each `DumpLine`'s `__dict__`, fields set, extra and private slots through
Pydantic's member descriptors in batched `map` passes, avoiding an argument
tuple built from Rust per call, and skips the recursive tag union when no dumped
node carries a tag. Output and equality are unchanged. Locally the dump cost
ceiling measured 0.4921 units (1.51 ms against a 3.07 ms calibration unit) in
the full suite and 0.5047-0.5078 units in three isolated runs; the plain
safe-slot version had measured 0.54-0.70. The Linux CI runner (CPython 3.12)
measured 0.633 units, above the 0.53 ceiling that had been calibrated against
the removed `unsafe` helpers. Keeping the binding free of `unsafe` code was
chosen over that speed, so the `dump` entry in `MAX_COST_UNITS` is deliberately
raised to 0.70 (about 10% headroom over the CI measurement). No faster safe
construction was found: `dict(zip(...))` and pre-sized dict copies were not
faster than the current descriptor passes.

The smaller fast-load margin and intermittent benchmark failures are an
accepted, documented caveat, not an open blocker or a claim of repeatability.
After all local gates completed on the final safe build, 70 fresh-process
isolated repeats passed 60/70 at one-minute host load averages of 8.70-9.21
(the shared host was not idle). Printed ratios were 0.9x (37), 1.0x (30) and
1.1x (3); the ten failures measured 1.102-1.134x and were retained, not
retried away. An earlier safe-loader run passed 64/70 at loads of 21.29-28.31.
The full benchmark suite passed 31/31 immediately before the repeats. Four hundred alternating pairs on the same 8,431-line IOS
input measured:

| Safe-loader workload | Best | Median |
|---|---:|---:|
| `HConfig.from_text` | 364.375 us | 371.521 us |
| `HConfig.from_lines(tuple)` | 394.208 us | 401.209 us |
| Tuple/text elapsed ratio | 1.08187 | 1.07991 |

Paired-sample host load was 17.10 / 21.29 / 15.74 (one/five/fifteen minutes).
The ratio is close to the unchanged 1.1x bound; these measurements do not
establish reliable passes on an idle host.

The final layer also makes `convert_to_set_commands` borrow section names from
the input instead of allocating an owned `String` per section. Output is
unchanged and pinned by a Rust regression test covering padded and nested
sections, `{}`, `name }`, `};`, deep dedents and top-level leaves. Alternating
release-mode runs of 50 samples on a 16,002-line hierarchical configuration
measured 1.15 / 1.05 ms best with the change and 1.19 / 1.09 ms without it.
That is an allocation reduction within noise, not a claimed speedup.

## Copy and rendering layer measurements

These measurements include the preceding rules/remediation layer, not the final
stack. Each value is the median of three fresh-process medians, with 20 timed
calls per process after three warmups and garbage collection outside each call.
Both versions used CPython 3.13.13 and Pydantic 2.13.5 on an Apple M2 Max. The
v3 environment used hier-config 3.7.0 from PyPI; this layer's native extension
was built with `maturin develop --release --locked` using Rust 1.98.1, without PGO.

| Workload | Lines / nodes | v3.7.0 | Copy/render layer | Speedup |
|---|---:|---:|---:|---:|
| `copy.deepcopy()` | 8,431 / 7,423 | 112.341 ms | 0.057 ms | 1,978.1x |
| Copy one interface subtree | 6 nodes | 0.070 ms | 0.019 ms | 3.7x |
| Merge two configs | 2 x 8,431 / 7,423 | 40.761 ms | 4.889 ms | 8.3x |
| Render lines | 8,431 / 7,423 | 4.403 ms | 0.178 ms | 24.7x |
| Render lines with sectional exits | 8,431 / 7,423 | 24.275 ms | 0.245 ms | 99.2x |
| `dump()` | 8,431 / 7,423 | 14.898 ms | 2.636 ms | 5.7x |
| `dump_simple()` | 8,431 / 7,423 | 4.439 ms | 0.179 ms | 24.8x |
| Sorted traversal handles | 8,431 / 7,423 | 1.910 ms | 0.137 ms | 13.9x |
| `future()`, 5% changed | 8,431 / 7,423 | 11.242 ms | 0.278 ms | 40.4x |
| `unified_diff()`, 5% changed | 8,431 / 7,423 | 4.902 ms | 0.100 ms | 49.0x |

The IOS input is the default 1,000-interface generator in
`tests/benchmarks/test_benchmarks.py`. Both versions produce 7,423 nodes.
The second merge input and the future/diff target change `ip ospf cost` on
50 interfaces. Inputs and the future delta are prepared before timing. Merge
and subtree copy include construction of an empty destination; merge copies
both sources and records their instances. Rendering materializes a tuple in
both versions, using v3's `lines()` and v4's `to_lines()`. These synthetic
timings are not production throughput guarantees.

Cross-tree copies share unchanged text and accumulate merged branch tags
bottom-up. Stock Python merge/copy paths use the native traversal, while
subclass merge overrides and same-tree copy dispatch remain compatible.
Equal frozen `Instance` records can share Python identity; mutable per-node
instance lists remain independent and already-read lists remain live.
Lines carry depth through one walk and reuse sectional-exit prefix matches.
Dumps compute tag unions during their walk rather than traversing each branch
again. Batched handles validate all node ids before any Python allocations.

The unchanged performance assertions also pass:
`uv run --no-sync pytest tests/benchmarks/test_benchmarks.py
tests/benchmarks/test_perf_regression.py -m benchmark -v -s` (16 passed),
including the original 1.1x fast-load assertion. An initial run concurrent
with builds failed that relative assertion; an isolated rerun passed.
Repeating the unchanged assertion 70 times passed 66/70 while gates were
running concurrently, then 70/70 in isolation after the gates completed.
No thresholds, skips, or xfails were changed.

---

## Rules and remediation layer measurements

These are measurements of the rules and remediation layer on top of the Python
loading layer, not the final stack. On an Apple M2 Max with CPython 3.13.13,
each value is the median of three fresh-process medians, with 20 timed calls
per process after three warmups and garbage collection outside each call. The
v3 environment used hier-config 3.7.0 from PyPI. The v4 wheel was built with
`maturin build --release --locked` using Rust 1.98.1, without PGO. Inputs were
parsed once before timing, so the figures exclude parsing.

| Workload | v3.7.0 | Rules and remediation layer | Speedup |
|---|---:|---:|---:|
| IOS remediation, 5% changed | 9.607 ms | 0.157 ms | 61.3x |
| IOS remediation, 100% changed | 17.939 ms | 0.460 ms | 39.0x |
| IOS remediation, disjoint configs | 11.945 ms | 0.295 ms | 40.6x |
| IOS-XR remediation, 200 descriptions changed | 36.927 ms | 0.305 ms | 120.9x |
| IOS `future()`, 5% changed | 9.318 ms | 0.581 ms | 16.0x |
| `WorkflowRemediation` remediation and rollback, 5% changed | 20.200 ms | 0.325 ms | 62.1x |
| IOS `unified_diff()`, 5% changed | 4.856 ms | 0.101 ms | 48.1x |

The IOS input is the 1,000-interface generator from
`tests/benchmarks/test_benchmarks.py`: 8,431 lines and 7,423 nodes in both
versions. The 5% and 100% cases change `ip ospf cost` on 50 or all
interfaces. The disjoint case compares a 500-interface config with 500
unrelated loopbacks. The IOS-XR case uses the 1,000-interface XR generator
with 200 descriptions changed. Each workflow call constructs a new
`WorkflowRemediation` and reads both configs. These synthetic timings do not
predict production throughput.

Faster shared post-load work narrowed the margin of the unchanged
best-of-three 1.1x relative fast-load benchmark, because tuple input still
pays a fixed per-item extraction cost. Before the fix, 60 alternating paired
samples on its 8,431-line input measured text at 0.360 ms and tuple loading
at 0.397 ms (medians): a median tuple/text ratio of 1.101, with 31 pairs
above 1.1x. The assertion passed 66 of 70 runs. Exact `str` tuple items now
take a type-pointer check and are collected into preallocated vectors. After
the fix, 120 paired samples measured text at 0.369 ms and tuple loading at
0.394 ms: a median ratio of 1.067, with one pair above 1.1x. The unchanged
assertion passed 70 consecutive runs. Timings vary with system load.

---

## Python loading layer measurements

These are measurements of the loading layer on top of the parser layer, not
the final stack. On an Apple M2 Max with CPython 3.13.13, each value is the
median of three fresh-process medians, with 20 timed calls per process after
three warmups and garbage collection outside each call. The v3 environment
used hier-config 3.7.0 from PyPI; the v4 extension was built in release mode
with Rust 1.98.1 and without PGO. Each synthetic IOS input has 6,001 lines and
produces 4,801 nodes in both versions.

| Workload | v3.7.0 | Loading layer | Speedup |
|---|---:|---:|---:|
| Pre-split tuple | 34.646 ms | 0.462 ms | 75.0x |
| Fast-load string | 34.800 ms | 0.419 ms | 83.0x |
| Construct workflow from two strings | 72.365 ms | 0.575 ms | 125.8x |

The input consists of a hostname and 1,200 interfaces, each with a unique
description and address, `no shutdown`, and a `!` separator. The v3 workflow
constructs two configs with `get_hconfig()` before creating the workflow; v4
uses `WorkflowRemediation.from_strings()`. Timings include construction but
not remediation. They are synthetic, not production throughput guarantees.

For the unchanged relative benchmark's 8,431-line input, 120 alternating
paired samples measured text at 0.473 ms and tuple loading at 0.514 ms
(medians), with a median paired tuple/text ratio of 1.087; 9 pairs exceeded
1.1x. The existing best-of-three 1.1x assertion passed 70 consecutive runs;
timings vary with system load.

---

## Parser layer measurements

The parser optimization layer was measured independently, on top of the
preceding storage layer. These results are not timings from the later layers or
the 4.0 release figures below. Each value is the median of three fresh-process
runs; each run reports the median of 25 parses, or five for the largest input.
Inputs were warmed up first and garbage collection ran outside timed calls.
Both versions used CPython 3.15.0 on an Apple M2 Max; the native extension was
compiled with `maturin develop --release --locked` without PGO. Node counts
matched between versions.

| Generated workload | Lines | Nodes | v3.7.0 | Parser layer | Speedup |
|---|---:|---:|---:|---:|---:|
| Cisco IOS, small | 1,231 | 1,103 | 7.912 ms | 0.152 ms | 52.1x |
| Cisco IOS, medium | 10,031 | 8,823 | 66.141 ms | 0.625 ms | 105.9x |
| Cisco IOS, large | 48,431 | 42,423 | 334.722 ms | 2.729 ms | 122.6x |
| Cisco IOS-XR | 10,009 | 9,007 | 91.130 ms | 1.088 ms | 83.7x |
| Cisco IOS, Unicode descriptions | 10,031 | 8,823 | 66.305 ms | 0.804 ms | 82.5x |

The IOS and IOS-XR generators are from `tests/benchmarks/test_benchmarks.py`,
using 120, 1,200 and 6,000 IOS interfaces and 1,000 XR interfaces. The Unicode
case replaces generated descriptions with accented and CJK text. These
synthetic parse timings do not predict production throughput.

For an 8,431-line tuple input, reusing the fast loader's indentation scan
measured 0.680 ms versus 0.726 ms before that change (one best-of-three
measurement each). At that layer the optional relative fast-load benchmark still failed:
tuple loading took 0.693 ms versus 0.561 ms for text parsing. The subsequent
loading layer addresses Python input extraction without changing its 1.1x
assertion.

---

## Executive Summary

In the original 4.0 measurements, on a 10,000-line Cisco IOS configuration
(8,823 nodes), hier_config 4.0 achieves
**3x to 259x speedups** across core operations compared to the pure-Python 3.x
baseline:

| Operation | 4.0 (Rust Core) | 3.x (Pure Python) | Speedup | Result Category |
|---|---:|---:|---:|---|
| **`copy.deepcopy()`** | **0.52 ms** | 134.56 ms | **259x** | New tree / memory clone |
| **`get_hconfig` (50k lines)** | **10.04 ms** | 384.76 ms | **38x** | Scalar / tree creation |
| **`get_hconfig` (10k lines)** | **1.97 ms** | 61.28 ms | **31x** | Scalar / tree creation |
| **`get_hconfig` (1k lines)** | **0.25 ms** | 7.10 ms | **28x** | Scalar / tree creation |
| **`config_to_get_to` (remediation)** | **0.98 ms** | 11.55 ms | **12x** | New remediation tree |
| **`dump()`** | **2.43 ms** | 18.65 ms | **7.7x** | *N* Python objects |
| **`all_children_sorted()`** | **0.29 ms** | 2.35 ms | **8.1x** | *N* Python objects |

*Measured on Apple Silicon (Apple M2 Max), CPython 3.12, release build (`maturin develop --release`).*

### Real-World Operational Impact

In large-scale network automation pipelines evaluating fleets of edge routers,
data center switches, and route reflectors:

1. **Minutes become seconds**: Processing 1,000 devices with 10k-line
   configurations previously required over a minute of pure CPU time just for
   parsing and remediation diffing. In 4.0, the core computation finishes in
   under 3 seconds.
2. **Elimination of multiprocessing overhead**: In 3.x, CPU-bound tree diffing
   held the Python Global Interpreter Lock (GIL). Parallelizing workloads across
   cores required `multiprocessing`, incurring high memory overhead and
   inter-process serialization costs. The 4.0 Rust core releases the GIL during
   heavy native diffing and parsing, allowing standard Python thread pools
   (`concurrent.futures.ThreadPoolExecutor`) to saturate all CPU cores with a
   shared memory footprint.
3. **Sub-millisecond rollbacks and simulations**: Complex simulation workflows
   calling `future()` and computing inverse rollbacks frequently duplicate
   trees. The 259x speedup in `deepcopy` makes multi-stage state projections
   virtually instantaneous.

---

## Why Pure Python Hit a Wall (The 3.x Bottlenecks)

The pure-Python 3.x architecture organized configuration lines into a tree of
`HConfig` and `HConfigChild` objects, backed by `HConfigChildren` collections.
While flexible and idiomatic, this architecture faced fundamental CPython
overhead at scale:

### 1. Object Explosion and Allocator Pressure

A 10,000-line network configuration contains roughly 8,800 distinct hierarchical
nodes. In 3.x, every single node was an independent Python object instance:

- Each node allocated its own `__dict__`, a child list, sets for tags and
  comments, an integer order weight, and references to parent and driver objects.
- Parsing a single large configuration resulted in tens of thousands of heap
  allocations managed by the CPython memory allocator and garbage collector.
- Walking the tree meant chasing pointers across scattered memory, destroying
  CPU cache locality.

### 2. Recursive Lineage and Pattern Matching in Bytecode

Remediation calculation (`config_to_get_to`) requires comparing two trees node
by node. For every candidate difference, the engine must evaluate:

- Driver lineage matchers (`MatchRule` tuples) against the node's ancestor path.
- Regular expressions for idempotency, sectional exits, and ordering.
- Sorting child nodes by `order_weight` and insertion index.

In 3.x, all of this executed in Python bytecode. Ancestor paths were
constructed as temporary Python tuples, regex patterns were evaluated via the
`re` module, and sorting required allocating intermediate lists at every level of
the tree.

### 3. The `deepcopy` Nightmare

Network remediation often projects future configurations (`future()`) and
validates rollbacks by cloning the running or remediation tree.

In Python, `copy.deepcopy` is notoriously slow: it recursively inspects each
object, looks up its class, checks for `__deepcopy__`, allocates a new instance,
and maintains a memo dictionary of already-copied references to guard against
cycles. For an 8,823-node tree, `copy.deepcopy` spent **134.56 ms** just
duplicating Python objects.

---

## The 4.0 Architecture Shift

hier_config 4.0 re-architected the entire tree, parsing, and diffing pipeline
around native Rust primitives:

```
┌────────────────────────────────────────────────────────┐
│                   Python Consumer                      │
│      (WorkflowRemediation, get_hconfig, Views)         │
└───────────────────────────┬────────────────────────────┘
                            │ PyO3 Native FFI
┌───────────────────────────▼────────────────────────────┐
│                    hier_config_py                      │
│   (PyHConfig, PyHConfigChild, Handle Lifecycle)        │
└───────────────────────────┬────────────────────────────┘
                            │ Native Rust Calls
┌───────────────────────────▼────────────────────────────┐
│                   hier_config_core                     │
│  ├── Arena<Node> (Contiguous node vector)              │
│  ├── NodeId (Generational indices, 0-cost handles)     │
│  ├── Arc<str> (Zero-copy shared string slices)         │
│  ├── Native Parser (Fast indentation & banner parser)  │
│  ├── Compiled Regex Sets (Pre-compiled driver rules)   │
│  └── Remediation Diff Engine (Single-pass tree diff)   │
└────────────────────────────────────────────────────────┘
```

### Key Architectural Invariants

1. **Generational Arena Allocation (`Arena<Node>`, `NodeId`)**:
   Instead of allocating thousands of individual heap objects, trees are stored
   in contiguous arrays. A `NodeId` is a lightweight generational index (index +
   generation counter) that guarantees safe, constant-time O(1) lookups with
   perfect cache locality.
2. **Zero-Copy String Sharing (`Arc<str>`)**:
   Configuration lines, tags, and comment strings are stored as immutable
   atomic reference-counted string slices (`Arc<str>`). Node operations,
   traversals, and tree clones do not re-allocate strings.
3. **Instantaneous Tree Duplication**:
   Because nodes live in an arena and strings are immutable `Arc<str>`
   references, `deepcopy` in 4.0 simply clones the arena's underlying vector and
   increments string reference counts in native code. What took 134.56 ms in
   Python takes **0.52 ms** in Rust (down to **0.06 ms** in the hot-path
   microbenchmark).
4. **Pre-Compiled Rule Engines**:
   Driver rules, lineage patterns, and sectional overwrite rules are compiled
   into optimized native matchers and regex sets at driver initialization,
   removing regex overhead from per-line diff loops.
5. **Whole-Program Optimization (`[profile.release]`)**:
   The workspace is configured with `lto = "fat"` and `codegen-units = 1`. This
   enables link-time optimization and cross-crate inlining across the
   `hier_config_core` and `hier_config_py` boundary, allowing native methods to
   inline directly into PyO3 binding wrappers.

---

## Detailed Benchmark Suite

### 1. Scaling Across Configuration Sizes

To measure scaling characteristics across small, medium, and massive router
configurations, the test harness measured Cisco IOS configurations of varying
sizes:

| Benchmark Target | Line Count | Node Count | 4.0 Time | 3.x Time | Speedup |
|---|---:|---:|---:|---:|---:|
| **Parse (1k lines)** | ~1,000 | ~880 | **0.25 ms** | 7.10 ms | **28.4x** |
| **Parse (10k lines)** | ~10,000 | 8,823 | **1.97 ms** | 61.28 ms | **31.1x** |
| **Parse (50k lines)** | ~50,000 | ~44,100 | **10.04 ms** | 384.76 ms | **38.3x** |
| **Remediation (10k lines)** | ~10,000 | 8,823 | **0.98 ms** | 11.55 ms | **11.8x** |
| **Remediation (50k lines)** | ~50,000 | ~44,100 | **4.85 ms** | 58.18 ms | **12.0x** |

As configuration size increases from 1k to 50k lines, pure Python's parsing
slows down quadratically under memory pressure and garbage collection overhead,
while the Rust arena scales linearly with line count.

### 2. Operational Breakdown on 10k-Line Benchmark

Min-of-25 wall clock timings on a generated 10,000-line Cisco IOS configuration
(8,823 nodes) comparing the 4.0 release build against the 3.x baseline:

```
Operation          4.0 (Rust)        3.x (Python)     Speedup
─────────────────────────────────────────────────────────────
deepcopy              0.52 ms          134.56 ms       259.0x  ████████████████████
get_hconfig (50k)    10.04 ms          384.76 ms        38.3x  ███
get_hconfig (10k)     1.97 ms           61.28 ms        31.1x  ██
config_to_get_to      0.98 ms           11.55 ms        11.8x  █
all_children_sorted   0.29 ms            2.35 ms         8.1x  ▋
dump()                2.43 ms           18.65 ms         7.7x  ▌
```

---

## The CPython Allocation Boundary

Notice that the speedups range from **7.7x** to **259x**. Why is the spread not
uniform?

The answer lies in **what an operation returns** and whether it crosses the
CPython allocation boundary.

### Rust-Bound vs. CPython-Bound Operations

| Category | Operations | What Returns to Python | Primary Cost Driver | Speedup Range |
|---|---|---|---|---|
| **Rust-Bound** | `parse`, `fast_load`, `deepcopy`, `remediation` | A single scalar, string, or root handle | Native Rust execution | **12x – 259x** |
| **CPython-Bound** | `dump()`, `all_children_sorted()` | *N* individual Python objects (one per node) | CPython object allocation & GC | **7x – 8x** |

### The Math of Object Materialization

In an 8,823-node configuration:

- In 3.x, the `HConfigChild` objects were *already* in Python memory. An
  operation like `all_children_sorted()` merely yielded references to objects
  that had already been allocated during parsing.
- In 4.0, nodes live in the Rust arena. When Python calls
  `all_children_sorted()`, the Rust engine must allocate 8,823 `HConfigChild`
  Python handle objects to give Python code access to each node.

How fast can CPython allocate 8,823 objects?

Direct micro-benchmarks measuring pure CPython allocation show:
- Allocating 8,823 *empty* Python `__slots__` objects (`object.__new__`) costs
  **0.537 ms**.
- The entire pure-Python 3.x traversal took 2.348 ms.

$$\text{Theoretical Speedup Ceiling} = \frac{2.348\text{ ms}}{0.537\text{ ms}} \approx 4.4\text{x}$$

Even if the native Rust traversal and sorting took **0.000 ms** (infinitely
fast), the end-to-end Python call could not exceed ~4.4x if it interned full
Python objects, purely because CPython must allocate memory for 8,823 handles!

### Profiling the Python FFI Split

Profiling the 4.0 hot paths with native probes revealed where time is spent:

| Operation | Python-Visible Wall Clock | Pure Rust Core Time | Spent Crossing into CPython |
|---|---:|---:|---:|
| **`dump()`** | 0.941 ms | 0.106 ms | **89%** |
| **`all_children_sorted()`** | 0.294 ms | 0.025 ms | **93%** |
| **`remediation`** | 0.392 ms | 0.297 ms | 24% |
| **`get_hconfig` (parse)** | 0.672 ms | 0.587 ms | 13% |
| **`fast_load`** | 0.604 ms | 0.553 ms | 8% |

For `dump()` and iteration, **89% to 93% of the execution time is spent inside
the CPython runtime** allocating objects, setting dictionary keys, and creating
tuples. The Rust computation is virtually instant (25 microseconds for
iteration; 106 microseconds for dump serialization).

### Beating the Python Construction Floor in `dump()`

`HConfig.dump()` produces a collection of `DumpLine` objects representing the
entire configuration tree as structured records.

In pure Python:
- Constructing 8,823 `DumpLine` models via standard Pydantic validation took
  **12.45 ms**.
- Pydantic v2's `model_construct()` was actually slower (**12.93 ms**).
- The fastest possible pure-Python construction (`object.__new__` plus slot
  assignment, sharing an empty frozenset) took **3.86 ms**.

In 4.0, Rust populates the underlying Python instance dictionaries directly
via the Python C-API without executing Python bytecode. As a result, 4.0
achieves **2.43 ms** for `dump()` — **faster than the theoretical pure-Python
allocation floor**.

---

## Iterative Optimization Passes

The headline numbers were not achieved in a single pass. Achieving them required
systematic profiling and tuning across five distinct phases:

### Pass 1: The Initial Rust Core & Binding
The initial migration implemented the arena allocator, regex matching, and
remediation diff in Rust. This established the baseline 10x–30x speedups for
parsing and diffing, but revealed that `dump()` was initially slower than pure
Python due to per-node Pydantic validation crossing the FFI boundary.

### Pass 2: Compiler Flags & Cross-Crate LTO
Cargo's stock release profile disables Link-Time Optimization (LTO) and compiles
16 separate codegen units. Because `hier_config_core` and `hier_config_py` are
distinct crates, hot-path functions could not be inlined across the crate
boundary.
Enabling `[profile.release]` with `lto = "fat"`, `codegen-units = 1`, and
`opt-level = 3` yielded an immediate **15% to 25% throughput gain** across all
operations.

### Pass 3: Memory Sizing & Hot-Path Allocation Pruning
Profiling with native allocation profilers exposed hidden vector re-allocations:
- **Arena capacity reservation**: `load_fast` was modified to call
  `tree.arena.reserve(lines.len())` upfront. Previously, large parses grew the
  arena repeatedly, copying 208-byte node structs on each expansion.
- **Ordered child optimization**: `collect_all_children_sorted` previously
  allocated and sorted a temporary `Vec` at every level of the tree. Because
  `order_weight` is left at default (0) on over 99% of nodes, a fast-path
  `children_already_ordered()` check was added. When children are already in
  order, the walk iterates the existing slice directly, eliminating thousands of
  heap allocations per traversal.
- **Sized traversal hints**: Traversal algorithms were updated to reserve
  capacity based on exact tree size hints, preventing repeated reallocations
  during whole-tree walks.

### Pass 4: Entry API Caching
The PyO3 handle interning cache initially used `cache.get()` followed by
`cache.insert()`, hashing every `NodeId` twice on cache misses. Switching to
the standard library `Entry` API eliminated the redundant hash lookup for every
child handle created.

### Pass 5: Non-Interning Bulk Traversals
During the rewrite's optimization experiments, bulk tree traversals were
measured using eager native tuples rather than lazy Python generators.
Furthermore, handles created during bulk traversals bypass the persistent
interning cache, eliminating weakref tracking overhead and allowing CPython to
reclaim handle memory immediately after use. This reduced iteration time by
another **61%** in that experiment. These are historical measurements, not
a blanket API return-type promise; consult the
[migration reference](../user/rust-core-changes.md#traversal-return-types)
and current stubs for the supported iterator/collection contracts.

### Pass 6: Storage Foundation and Native Criterion Harness
`Tree` storage is now private to the core crate. Bindings, parser,
remediation and platform code read nodes through accessors (`get`,
`storage_len`) and update them through narrow setters. This keeps the
child-index invariants in one module. On top of that boundary:

- **Indexed child lookup**: `Children` keeps its text index in a
  `foldhash`-hashed map. The index is maintained when children are inserted,
  removed or reordered, and `get_at` gives positional access without
  rebuilding the index.
- **Arena reservation**: `Tree::reserve_nodes` sizes the arena before bulk
  insertion. `shrink_node_storage` releases capacity only after a large
  overestimate, so estimates that are close never cause a reallocation.
- **Insertion primitives**: `add_parsed_child` (which rejects stale parents
  and empty text) and `append_shared_child` (which appends without a
  duplicate check and keeps the first indexed child) are building blocks for
  later parser and copy work.

Measured on an Apple M2 Max with CPython 3.15. Each figure is the median of
three alternating fresh-process runs; each run takes the median of 25
samples (5 for the 50k and `deepcopy` cases) after a warm-up call. The
configs come from the generators in `tests/benchmarks/test_benchmarks.py`.
Remediation inputs change 100 OSPF costs (10k) or 200 (50k).
`future()`, `rollback_config` and the diff rows use 1,000 interfaces with 100
changes. `rollback_config` builds a fresh `WorkflowRemediation` for each
sample. The other workloads use the 10k-line tree.

| Workload | v3.7.0 (ms) | v4.0 baseline (ms) | Pass 6 (ms) | vs v3.7.0 | vs v4.0 baseline |
|---|---:|---:|---:|---:|---:|
| `get_hconfig` IOS 1k | 7.79 | 0.30 | 0.24 | 32.3x | 1.25x |
| `get_hconfig` IOS 10k | 65.92 | 2.12 | 1.59 | 41.6x | 1.34x |
| `get_hconfig` IOS 50k | 421.55 | 10.15 | 7.52 | 56.0x | 1.35x |
| `get_hconfig` IOS-XR 10k | 92.17 | 5.76 | 5.30 | 17.4x | 1.09x |
| `config_to_get_to` 10k | 12.52 | 3.75 | 2.29 | 5.5x | 1.64x |
| `config_to_get_to` 50k | 58.95 | 32.76 | 21.87 | 2.7x | 1.50x |
| `future()` | 12.69 | 1.21 | 0.71 | 17.9x | 1.71x |
| `rollback_config` | 120.36 | 6.82 | 4.63 | 26.0x | 1.47x |
| `unified_diff()` | 4.70 | 0.35 | 0.17 | 27.4x | 2.05x |
| `difference()` | 16.22 | 2.87 | 1.69 | 9.6x | 1.70x |
| `copy.deepcopy()` | 182.76 | 0.15 | 0.10 | 1847.2x | 1.47x |
| `str()` | 31.68 | 1.16 | 1.14 | 27.8x | 1.01x |
| `dump()` | 17.71 | 3.87 | 3.90 | 4.5x | 0.99x |
| `all_children_sorted()` | 2.13 | 0.42 | 0.41 | 5.2x | 1.01x |
| `merge()` | 25.18 | 29.38 | 30.18 | 0.8x | 0.97x |

Rendering, `dump()` and sorted traversal are bound by building CPython
objects, so this pass leaves them unchanged. `merge()` is still slower than
v3.7.0; making it faster is left for future work.

#### Native benchmarks with Criterion

`crates/hier_config_core/benches/workflows.rs` benchmarks the core crate
directly, with no Python overhead:

```bash
cargo bench --locked -p hier_config_core --bench workflows
```

The benchmark groups cover:

- parsing, including `fast_load_ios_10k`
- tree operations on the 10k config: deep copy, `all_children_sorted`,
  dump, rendering lines and `to_lines`, and merge
- remediation, including the disjoint-500 and XR 10k cases
- `future_1000_interfaces`, `future_flat_additions_4000` and
  `rollback_1000_interfaces`
- unified diff and difference

`criterion` and `mimalloc` are dev-dependencies used only by this harness.
The library and the wheels never link `mimalloc`.

---

## Performance Guardrails in CI

Performance gains can easily regress if a future PR introduces accidental
allocations, disables compiler inlining, or adds redundant FFI crossings.

To protect these gains, hier_config enforces an automated performance gate in
CI (`tests/benchmarks/test_perf_regression.py`).

### The Problem with Millisecond Thresholds

Absolute wall-clock thresholds are sensitive to load and hardware differences
on shared CI runners. A workstation-only threshold is not evidence of a useful
budget on a different runner.

### The Calibration Unit Solution

Instead of measuring milliseconds, the regression test measures operations in
**calibration units**:

1. In the same test process, a fixed lump of pure-Python interpreter work
   (dictionary churn, string manipulation, and list joins) is timed. This
   establishes the machine's current execution speed as 1 unit:

   $$\text{1 Unit} = \text{Time to execute standardized Python calibration workload}$$

   The duration is measured for each run rather than assumed from a reference
   workstation.

2. Each hier_config operation is timed and divided by the calibration unit:

   $$\text{Cost in Units} = \frac{\text{Operation Elapsed Time (ms)}}{\text{Calibration Unit (ms)}}$$

This ratio can reduce common load effects, but native code and Python bytecode
do not necessarily scale proportionally across CPUs, operating systems or
architectures. A passing local Apple Silicon run does not establish that the
Linux CI budget is calibrated. Verify results on the actual runner before
claiming cross-platform calibration.

### Enforced CI Ceilings

The CI regression suite asserts upper bounds (`MAX_COST_UNITS`) against
a 400-interface configuration. The following recorded local measurements
explain the original budgets; current code and CI logs are authoritative:

| Operation | Observed 4.0 Cost | CI Ceiling (`MAX_COST_UNITS`) | Safety Margin |
|---|---:|---:|---|
| **`deepcopy`** | **0.020 units** (0.06 ms) | 0.030 units | 1.5x |
| **`iteration`** | **0.037 units** (0.11 ms) | 0.060 units | 1.6x |
| **`remediation`** | **0.123 units** (0.37 ms) | 0.190 units | 1.5x |
| **`fast_load`** | **0.162 units** (0.48 ms) | 0.240 units | 1.5x |
| **`parse`** | **0.184 units** (0.55 ms) | 0.270 units | 1.5x |
| **`dump`** | **0.266 units** (0.80 ms) | 0.370 units | 1.4x |

The gate detects costs exceeding those budgets. It does not guarantee that
every regression will be detected or attribute a failure to code rather than
runner effects.

---

## Where to Look Next

- [Performance Roadmap](performance-roadmap.md) — The theoretical headroom
  remaining, and the future API changes (such as converting `DumpLine` to a
  `__slots__` class) planned for 5.0.
- [Architecture Overview](architecture.md) — The internal design of the Rust
  core, memory layout, and PyO3 handle lifecycle.
- [3.x to 4.0 Migration Guide](../user/rust-core-changes.md) — Guide for
  upgrading existing codebases to hier_config 4.0.
