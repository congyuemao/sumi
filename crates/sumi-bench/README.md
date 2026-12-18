# sumi-bench

Repeatable CPU baseline and an opt-in headless GPU compositing experiment.

```powershell
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
cargo build --release --offline -p sumi-bench
.\target\release\sumi-bench.exe --quick
.\target\release\sumi-bench.exe --json crates/sumi-bench/results.json
.\target\release\sumi-bench.exe --filter composite --json crates/sumi-bench/composite.json
cargo --offline fmt -p sumi-bench
```

Filters are case-insensitive substrings of case names (e.g. `stroke.push`, `watercolor`, `memory`, `undo.fill`, `selection`, `canvas`, `files`). Unknown options and missing values fail. Each timing has one discarded warmup and three samples, with the middle and minimum reported. JSON contains the sorted raw samples, parameters, throughput, and memory payload bytes. Run on an idle machine with the same power settings and compiler; compare like parameters. This is CPU/core-library measurement, not GPU presentation, pen latency, or disk throughput.

Every run first measures how busy the machine is for half a second. Above 20 % it warns that the timings are unreliable, and `--json` records the figure as `cpu_busy_percent`.

## Performance guard

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/perf-guard.ps1 [-Base <revision>] [-Limit 2]
.\target\release\sumi-bench.exe --compare old1.json,old2.json new1.json,new2.json --limit 2
```

`scripts/perf-guard.ps1` builds sumi-bench from the previous release tag (or `-Base`) and from the working tree, runs the quick cases that need neither system fonts nor local files on both, alternating, twice, and compares them with `--compare`. Memory and GPU cases are left out. `--compare` takes the fastest sample of each case over the listed files and fails (exit code 1) when a case is more than `--limit` times as slow and at least `--floor-ms` (default 2) slower. Both builds run on the same machine at the same time, so the guard works on CI runners whose speed changes between runs; it is meant to catch a doubling, not a few percent. The CI workflow runs it on release tags and manual runs, after the package; the comparison goes to `target/perf-guard/report.md` and the job summary.

## GPU comparison

`--quick --filter composite` includes `composite.gpu.*` at **both** 800x600 and
4000x3000, with 1, 10 and 50 dense flat raster layers. `--filter composite.gpu`
runs just these paired cases. The deterministic fixtures cycle Normal, Multiply,
Screen, Overlay and Linear Dodge with fractional layer/pixel alpha and transparent
holes. They are built directly from independent u16 tile allocations, without
editor history. CPU and GPU use the same document and return straight RGBA8.

- `first`: empty source/output cache; allocation, complete upload, compute,
  synchronization, readback, row assembly and returned-image destruction timed.
  Device and shader creation are excluded and reported separately on stderr.
- `changed_full`: populated cache, exactly one source tile changed; one tile
  upload and complete canvas composite/readback. The unchanged baseline is
  restored outside each sample so every sample really uploads one changed tile.
- `changed_tile`: same edit, but only the affected 256x256 tile is composited and
  returned. This is the interactive comparison; other canvas tiles stay resident.
- `cpu_first`, `cpu_changed_full`, `cpu_changed_tile`: matching CPU calls on the
  identical baseline/changed documents. No full-frame CPU cache is assumed.

All cases retain the harness's one warmup and three measured samples. Run the
command three times and compare the smallest measured sample across runs; keep
JSON to preserve all samples. Shader-only timings are deliberately not reported.
CPU samples run before populating the GPU source cache for that fixture, to avoid
charging the CPU baseline for the extra resident GPU copy on shared-memory GPUs.
`SUMI_GPU_POWER=low` (default) or `high` selects wgpu's adapter power preference.
Adapter name, type, backend and driver are printed. No adapter produces a printed
skip; device, shader or validation failures fail the benchmark.

Memory lines report exact logical CPU source payload, GPU texture payload,
output/readback buffers, the 32 MiB reusable upload buffer, and dispatch metadata. Retained CPU snapshot references
share the source pixels; they are not another source-sized allocation. An edited
tile adds 512 KiB through copy-on-write. Process peak is cumulative, includes
driver/compiler/allocator effects and previous cases, and is **not** per-case GPU
residency. Upload submissions use at most 32 MiB per batch. Source atlases grow
by GPU copy without re-uploading unchanged tiles. Atlas capacity is retained
until cache clear/eviction. New atlases are explicitly cleared before upload:
this avoids reproducible stale texture contents on the tested Intel UHD 630
D3D12 driver. That initialization is included in cold-frame timing. The actual
benchmark fixtures are also compared against the CPU outside the timed samples.

The prototype is independent of sumi-app and sumi-mcp. It rejects folders, masks,
clipping, textures, effects, vector layers and unimplemented modes so callers can
use the CPU. See `sumi-gpu`'s API documentation and integration tests.

Use `--filter stroke.overpaint` to measure the 150 px blur, smudge and watercolor
tools on a layer that already has a pressure-varying 80 px airbrush stroke.
The base stroke follows the same arc and is painted outside the timer. Compare
these cases separately from `stroke.push` on a uniform fill, where blur can skip
unchanged pixels.

All fixture edits use `Editor::apply(Command)`. Fixture history is discarded using `history_limit=0`; timed editors restore the default 200-entry limit. Setup, fixture destruction and stroke builder creation are outside the timer. Timed command paths include command cloning, result destruction and undo bookkeeping. Live `push` timing excludes `finish` and commit, intentionally measuring only the point ingestion path; replay includes the complete command. Both paint onto an identical fully filled layer so mixing and erasing exercise existing pigment. Presets retain tool-specific pressure settings. A deterministic polyline of 1001 points has 2000 px total arc length and pressure 0.2–1.0. Quick uses 800x600, a 400 px arc, 201 points and a 400x400 transform/selection, retaining layer counts, brush sizes and 20 px growth. Full uses 4000x3000 and a 2000x2000 painted selection.

Compositing uses Normal/Multiply/Screen, opacity 0.7, clipping, a painted mask, a normal folder and a pass-through folder. The 1-layer fixture necessarily has empty folders and no clipped sibling; 10/50-layer fixtures exercise both folders and clipping. Tile timing uses the fully occupied (0,0) tile; composite_tile reuses an output allocation, RGBA8 methods include allocation/conversion. Full renders include partial edge tiles. Throughput uses canvas pixels or full tile pixels, not hidden-layer work.

Memory starts three fresh child processes for each layer count, fills all pixels through commands, and reads `GetProcessMemoryInfo.PeakWorkingSetSize`. It reports the median of three process lifetime peaks, including fixture allocation/transient command bookkeeping, allocator/OS overhead and runtime startup. Timings on memory rows cover child startup, fixture creation, query and teardown with no warmup. Stored payload counts each distinct live pixel buffer once at 256 × 256 × 8 bytes, including edge padding. It excludes masks, maps and history. These solid layers share tiles until edited. A textured painting with many distinct tiles will need more memory. Non-Windows peak is 0 (unavailable). Peak measurement failure on Windows aborts. The child option is internal.

Undo has separate apply, undo, redo and complete-cycle rows. Magic wand selects a uniform, fully connected flattened canvas (tolerance/gap/expand=0). Transform uses bicubic. Canvas operations have one fully filled raster layer. Files use the 10-layer compositing fixture; solid colors compress well, so file timings do not model noisy artwork. PNG export measures flattening + in-memory encoding, excluding filesystem I/O. Save/load time includes dropping the returned value. The harness does not profile functions: bottleneck attribution in the baseline is a hypothesis based on operation timings and source inspection.

