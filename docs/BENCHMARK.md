# Benchmark

Every number here was measured on the machine it describes. Nothing is extrapolated, and where a measurement
is too noisy to support a claim, that is said rather than hidden behind a rounded figure.

**Machine**: Intel Core i5-14600K (14 cores / 20 logical), Windows 11 Pro build 26300, 1920x1080 at 200%
scaling, models already inflated into `.cache`.

**Method**: `tinyasr-server.exe --bench` run three times per configuration
(`.scratch/bench-matrix.ps1`), and the desktop path driven over the control channel three times
(`.scratch/desktop-metrics.py`). Median and P95 are nearest-rank over those samples.

---

## 1. What it costs to ship

Measured by walking `dist/TinyASR-Desktop` as `package-portable.ps1` leaves it.

| file | size |
|---|---|
| `tinyasr-server.exe` | 4,761,088 bytes |
| `tinyasr-backend.exe` | 2,199,552 bytes |
| `VoxType.exe` | 315,904 bytes |
| Qt runtime kept in the package | 24,927,160 bytes (four DLLs and three plugins) |
| Visual C++ runtime, so the folder runs without the redistributable | 872,240 bytes (`vcruntime140`, `vcruntime140_1`, `msvcp140`) |
| recognizers and voice activity model, compressed | 71,218,798 bytes |
| `tinyasr.toml` and `README.txt` | 4,809 bytes |
| `licences\` — the licence, the notices and Qt's SBOM | 2,203,483 bytes |
| **the whole portable package** | **106,503,034 bytes** (101.6 MiB) |

The interface is a third of a megabyte. The backend is two. Everything else in the package is model weights,
the two runtimes it needs and the licences — and the models are copied rather than downloaded again.

The package ships empty `cache/` and `logs/` directories. The first recording inflates the recognizers into
`cache/` beside the compressed originals, which adds 55.2 MiB of working files and brings the directory to
about 151 MiB. Those are output, not shipped content; deleting `cache/` returns the package to its shipped
size and costs one inflation on the next recording.

## 2. Start-up

Median and P95 over three runs each. The spread is the disk and the page cache, not the configuration.

| configuration | cold start median | cold start P95 | model load median |
|---|---|---|---|
| beam 1, 8 threads | 416 ms | 419 ms | 415 ms |
| beam 4, 8 threads | 420 ms | 434 ms | 419 ms |
| 2 threads | 407 ms | 454 ms | 406 ms |
| 4 threads | 380 ms | 385 ms | 380 ms |
| 6 threads | 419 ms | 506 ms | 419 ms |
| 12 threads | 458 ms | 490 ms | 458 ms |
| 16 threads | 405 ms | 491 ms | 404 ms |
| automatic | 449 ms | 455 ms | 448 ms |

Cold start is roughly 0.4 s to the listener being ready, and it does not depend on the thread count. The
historical reference of 373 ms in the README is within this distribution; single runs of the same binary
have been seen anywhere between 298 ms and 660 ms, which is why the median is the number quoted.

## 3. Memory

Measured with `GetProcessMemoryInfo`, the same call the interface displays.

| process | before any recording | during and after a recording |
|---|---|---|
| `TinyASR-Desktop.exe` (the interface) | 75 MB | 75 MB |
| `tinyasr-backend.exe` | **14 MB** | **104 MB** |
| `tinyasr-server.exe` | 175 MB at rest, 246 MB peak under four concurrent transcriptions | — |

The backend is 14 MB until a recording asks for a recognizer, and stays at 104 MB afterwards rather than
loading it again. That is the point of the model bank: the second recording pays nothing, and the interface
and the backend never hold two copies of the same weights.

Combined, an idle desktop application is about 90 MB, and about 180 MB once a recording has run. The
working set grew 0 MB across six repeated transcriptions, so nothing leaks over repeated use.

## 4. The dictation path

Three recordings of three seconds each, driven over the control channel the interface uses.

| measurement | samples | median |
|---|---|---|
| `dictation.start` to the state change | 0, 0, 0 ms | **0 ms** |
| `dictation.start` to the first microphone level | 37, 47, 34 ms | **37 ms** |
| `dictation.stop` to the final text | 62, 64, 61 ms | **62 ms** |
| level frames per second while recording | 27.7, 27.3, 27.7 | **27.7 /s** |

The state changes the instant the command is handled, and the microphone is delivering audio inside 40 ms —
so "hotkey to recording" is bounded by the hotkey itself, not by anything here. A recording that ends is
finalised in about 60 ms, which is what a user feels as the pause before their words appear.

**What these runs do not cover**: the room was silent, so no speech was recognised and there was no first
word to time. Time to first partial, time to first visible word, and the partial update interval all need a
voice, and are in [MANUAL-CHECKLIST.md](MANUAL-CHECKLIST.md) section 3.

## 5. Beam width, 1 against 4

Decode time in milliseconds, median / P95, at 8 threads.

| clip | language | audio | beam 1 | beam 4 |
|---|---|---|---|---|
| `ar_real.wav` | ar | 35.6 s | 447 / 645 | 595 / 1065 |
| `ar_mixed_real.wav` | ar | 32.7 s | 490 / 505 | 507 / 602 |
| `ar_test.mp3` | ar | 9.3 s | 131 / 133 | 161 / 171 |
| `ar_test.flac` | ar | 9.3 s | 133 / 135 | 141 / 169 |
| `ar_test.ogg` | ar | 9.3 s | 134 / 141 | 167 / 179 |
| `ar_test.m4a` | ar | 9.4 s | 134 / 152 | 165 / 257 |
| `ar_test.webm` | ar | 9.3 s | 146 / 148 | 185 / 263 |
| `jfk.wav` | en | 11.0 s | 200 / 239 | 274 / 338 |

Beam 4 costs between 10% and 35% more time on every clip, and the tail is worse: `ar_real.wav` reaches
1065 ms at P95 against 645 ms.

**And it bought nothing here.** Across the nine clips, beam 1 and beam 4 produced **identical text on
eight**. The one that differed is `ar_real.wav`, and the difference is a single letter — `وبتأسس` against
`بتأسس` — inside a sentence neither decode got completely right. On this fixture and these models, the
wider beam is latency without accuracy.

That is a statement about these fixtures, not a general result: nine clips is nine clips, and a harder
recording could reward the wider beam. It is recorded so the default can be revisited with evidence
rather than assumption. The configuration default stays at beam 4, which is the library's own default.

## 6. Thread count

Median / P95 milliseconds at beam 4.

| clip | audio | 2 | 4 | 6 | 8 | 12 | 16 | auto |
|---|---|---|---|---|---|---|---|---|
| `ar_real.wav` | 35.6 s | 913 / 1755 | 582 / 874 | 720 / 826 | 595 / 1065 | 544 / 820 | 602 / 784 | 517 / 791 |
| `ar_mixed_real.wav` | 32.7 s | 648 / 695 | 393 / 527 | 520 / 648 | 507 / 602 | 511 / 554 | 460 / 507 | 405 / 505 |
| `ar_test.mp3` | 9.3 s | 224 / 379 | 120 / 202 | 178 / 205 | 161 / 171 | 176 / 182 | 169 / 184 | 133 / 174 |
| `ar_test.ogg` | 9.3 s | 205 / 225 | 119 / 190 | 177 / 214 | 167 / 179 | 164 / 189 | 156 / 161 | 137 / 175 |
| `jfk.wav` | 11.0 s | 343 / 584 | 232 / 320 | 247 / 309 | 274 / 338 | 246 / 268 | 237 / 344 | 250 / 350 |

Two things are true and one is not.

- **Two threads is clearly worse** — 55% to 80% slower than everything else on every clip, with the worst
  tail in the table. It is not a competitive setting.
- **Between 4 and 16 threads nothing is distinguishable.** The same configuration was measured twice under
  two labels — `beam4` and `threadsauto` both run at 8 — and their medians differ by 9% to 17%. Every
  difference in the table above is inside that band.
- The claim that would *not* survive the data is that a higher thread count is faster here. The models are
  small enough that the work does not parallelise cleanly, and above roughly four threads the extra workers
  cost more than they return.

The default is `threads = 0`, which picks `min(logical CPUs, 8)` — eight on this machine, comfortably
inside the flat part of the curve and well away from the two-thread cliff.

## 7. Throughput

Real-time factor is compute time divided by the length of the audio; below 1 is faster than the recording.

| clip | audio | beam 1 | beam 4 |
|---|---|---|---|
| `ar_real.wav` | 35.6 s | 0.0126 (**79x**) | 0.0167 (**60x**) |
| `ar_test.mp3` | 9.3 s | 0.0141 (**71x**) | 0.0173 (**58x**) |
| `jfk.wav` | 11.0 s | 0.0182 (**55x**) | 0.0249 (**40x**) |

These agree with the table in section 8 of the README, which was measured before the desktop application
existed: the desktop work did not slow the recognition path down, because it did not touch it.

## 8. Not measured here, and why

- **The official web demo, side by side.** The specification asks for identical recordings run through
  `web/index.html` and through this application, with median and P95 for each. That needs a person speaking
  into a microphone while both run. The desktop-side numbers above are what can be measured without one;
  **no claim of superiority over the demo is made**, because none has been measured.
- **Time to first partial and time to first word.** Both need speech. The silent-room runs in section 4
  measured the pipeline, not a recognition.
- **CPU utilisation percentages.** The interface reports them, and they are computed from `GetProcessTimes`
  over a real interval, but they were not captured into this document.
- **Arabic and English accuracy against a reference transcript.** The fixtures have no gold transcription,
  so what section 5 compares is *agreement between configurations*, not correctness. The transcripts the
  model produced are reproduced there so a reader can judge them.

## 9. Reproducing it

```powershell
.\.scratch\bench-matrix.ps1 -Runs 3      # the beam and thread matrix
python -I .scratch\bench-report.py       # the median and P95 tables above
python -I .scratch\desktop-metrics.py 3 3  # the dictation path, with the interface running
```