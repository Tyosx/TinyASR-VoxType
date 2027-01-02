# The TinyASR HTTP API

The API reference for `tinyasr-server.exe`, the standalone speech-to-text server that ships inside
[VoxType](../README.md). It speaks the same `POST /v1/audio/transcriptions` API that OpenAI, LM Studio,
Whisper-family desktop clients and dozens of other tools already expect, and it runs entirely on the CPU
with no internet access, no Python, no Docker and no FFmpeg for ordinary files.

Everything VoxType itself does is described in the [README](../README.md); this document is the contract
external clients see, and it is the part that must not regress.

- **Models**: TinyASR INT4 Zipformer — Arabic (`ar.tzf.gz`) and English/Russian/Ukrainian (`en-ru-uk.tzf.gz`),
  plus TinyLID for language detection, Silero VAD for voice activity and TinyPAR for paragraphing.
- **Speed**: a 35 s Arabic recording transcribes in roughly real time on a normal laptop CPU.
- **Size**: one 4.7 MB executable and five model files. Nothing else is installed.
- **Privacy**: uploaded audio is decoded in memory and never written to disk. The server is bound to `0.0.0.0`
  so other machines on your LAN can use it — see *Access from the local network* in section 2.

---

## 1. What is in this folder

```
tinyasr.toml                     configuration (see section 3)
start.ps1                        start the server
stop.ps1                         stop it
test-api.ps1                     end-to-end API tests against a running server
fixtures/                        real audio used by the tests and the benchmarks
runtime/                         the unmodified TinyASR Rust runtime (path dependency)
server/                          the server source (Rust)
  src/
    main.rs                      CLI: server, --transcribe FILE, --bench
    api.rs                       the OpenAI-compatible routes
    http.rs                      a small HTTP/1.1 server (keep-alive, SSE)
    multipart.rs                 multipart/form-data parser
    engine.rs                    model selection, LID, transcription
    audio.rs                     audio decoding and resampling
    inflate.rs                   gzip/DEFLATE decompressor (no dependencies)
    payload.rs                   JSON request bodies, base64, and a content-free diagnostic
    config.rs, log.rs, metrics.rs
BENCHMARK.txt                    the last benchmark run (regenerate with --bench)
logs/                            server log (created at runtime)
.cache/                          uncompressed model cache (created at runtime)

build-desktop.ps1                build the desktop application (backend and interface)
package-portable.ps1             collect the portable release into dist/
desktop/                         the Rust backend: capture, recognition, hotkeys, insertion, server control
  src/
    main.rs                      the control channel's application, settings and metrics
    stream.rs                    the streaming recognition session, one per recording
    mic.rs                       waveIn capture and the demo's resampler
    typer.rs                     text insertion and clipboard preservation
    serverctl.rs                 the HTTP server's lifecycle, as a supervised child process
    hotkeys.rs, channel.rs, trace.rs, sysinfo.rs, autostart.rs, client.rs, settings.rs, win.rs
frontend/                        the C++/Qt 6 interface: presentation only
  src/                           the window, the tray, the overlay, the waveform, the theme
  resources/                     the manifest, the version resource and the icon
dist/TinyASR-Desktop/            the portable package (created by package-portable.ps1)
docs/                            architecture, tests, benchmark, manual checklist
```

Everything is native Rust. The only external crates are `symphonia` (pure-Rust audio decoding) and the
`tinyasr` runtime itself, referenced by path. The gzip decompressor, the HTTP server, the multipart parser,
the TOML-subset config reader and the memory/CPU meters are all hand-written, so the executable has no
runtime dependencies beyond the Windows C library.

## 2. Install and run

You need [Rust](https://rustup.rs) (edition 2024, tested with rustc 1.98) and nothing else.

```powershell
cd server
cargo build --release
cd ..
.\start.ps1
```

`start.ps1` launches `server\target\release\tinyasr-server.exe`, waits until the port answers and prints
the address. The first start inflates the compressed models into `.cache\` (a few seconds); later starts
read the cache directly.

Stop it with:

```powershell
.\stop.ps1
```

Test it with:

```powershell
.\test-api.ps1
```

Each script clears the console when it finishes and leaves only its final result on screen.

### Command line

```powershell
.\server\target\release\tinyasr-server.exe --config tinyasr.toml   # run in the foreground
.\server\target\release\tinyasr-server.exe --help                   # every flag
.\server\target\release\tinyasr-server.exe --transcribe fixtures\ar_real.wav   # no server, just transcribe
.\server\target\release\tinyasr-server.exe --bench                  # write BENCHMARK.txt
```

Precedence is `tinyasr.toml` < `TINYASR_*` environment variables < command-line flags.

### Access from the local network

The server is bound to `0.0.0.0:8178`, so other machines on your LAN can reach it. `.\start.ps1` prints the
address it detected. Throughout this document `192.0.2.50` stands for whatever that address turns out to
be on your network — it is one of the ranges RFC 5737 reserves for documentation, so it is never anyone's
real address. To find yours:

```powershell
Get-NetIPConfiguration | Where-Object { $_.IPv4DefaultGateway } | Select-Object InterfaceAlias, IPv4Address
```

One inbound Windows Firewall rule (installed, elevated) keeps that port on the local subnet:

```powershell
# Set this to your own local subnet: 192.168.1.0/24, 10.0.0.0/24, and so on.
$subnet = '192.0.2.0/24'
New-NetFirewallRule -DisplayName "TinyASR Server LAN 8178" -Direction Inbound -Action Allow `
  -Protocol TCP -LocalPort 8178 -RemoteAddress $subnet -Profile Any
```

`-RemoteAddress` is what scopes the rule to the subnet — it is stored as the prefix plus its mask, so
`192.0.2.0/24` above is kept as `192.0.2.0/255.255.255.0`. Drop it and the rule would allow port 8178 from
anywhere. Remove the rule with `Remove-NetFirewallRule -DisplayName "TinyASR Server LAN 8178"`.

Two things to know about the current setup:

- **No API key is set**, so every machine on the subnet can transcribe without credentials. Set
  `server.api_key` in `tinyasr.toml` if that is too open.
- **The firewall is not filtering this network right now.** The Ethernet adapter is categorised `Public` and
  the `Public` profile is disabled, so inbound traffic is not being filtered at all. The rule above is stored
  and correct, and it takes effect the moment that profile is enabled — but today nothing enforces it. Traffic
  from the internet still cannot reach this machine unless your router forwards the port, which it does not by
  default.

To go back to loopback-only, set `host = "127.0.0.1"` in `tinyasr.toml` and restart; the firewall rule then
harmlessly matches nothing.

## 3. Configuration

`tinyasr.toml` is commented line by line. The keys that matter most:

| Key | Default | Meaning |
|---|---|---|
| `server.host` / `server.port` | `0.0.0.0` / `8178` | Bind address. `0.0.0.0` serves the LAN; `127.0.0.1` keeps it local. |
| `server.api_key` | `""` | When set, requests need `Authorization: Bearer <key>`. |
| `server.max_request_bytes` | 64 MiB | Largest upload accepted. |
| `server.max_concurrency` | `2` | Transcriptions decoded at once. |
| `server.max_audio_seconds` | `900` | Bounds decode memory. |
| `models.dir` | `.` | Where the `.gz` model files live. |
| `models.cache_dir` | `.cache` | Where the uncompressed copies are written. Delete to re-inflate. |
| `models.threads` | `0` | `0` picks `min(logical CPUs, 8)`. `1` is sometimes faster on desktops — measure. |
| `models.preload` | `true` | Load every model before the port opens. |
| `models.unload_idle_secs` | `0` | Unload models after this many idle seconds (`0` keeps them). |
| `defaults.language` | `auto` | `auto` runs TinyLID; any other value pins the language. |
| `defaults.auto_languages` | `["ar","en"]` | The only languages auto-detection may choose. |
| `defaults.beam` | `4` | Beam width; `1` is greedy and fastest. |
| `output.paragraphing` | `true` | Insert paragraph and line breaks with TinyPAR. |
| `lid.enabled` / `lid.vad` | `true` | Language detection, hearing only what VAD calls speech. |

## 4. The API

Base URL: `http://127.0.0.1:8178/v1` (locally) or `http://192.0.2.50:8178/v1` (from the LAN). Every example
below works against either; substitute your own address.

| Route | Method | Notes |
|---|---|---|
| `/v1/audio/transcriptions` | POST | The only transcription route. Multipart, or a raw `audio/*` body. |
| `/v1/models` | GET | Lists `tinyasr-ar`, `tinyasr-en`, `tinyasr` and `whisper-1`. |
| `/v1/languages` | GET | Non-standard: which languages auto-detection may pick, and what each model covers. |
| `/health` | GET | Non-standard: status, loaded models, counters, supported formats. |

`model` accepts `tinyasr` (default), `whisper-1` (alias for the same thing) or a specific model id such as
`tinyasr-ar` / `tinyasr-en`. `language` accepts `ar`, `en`, or any language the models actually cover
(`ar-EG`, `ar-Levantine`, `ru`, `uk`, …); leaving it out runs TinyLID and is restricted to
`defaults.auto_languages`.

### curl

```bash
# Arabic, explicit language
curl http://127.0.0.1:8178/v1/audio/transcriptions \
  -F "file=@fixtures/ar_test.mp3" \
  -F "model=tinyasr" \
  -F "language=ar"

# English through the OpenAI alias
curl http://127.0.0.1:8178/v1/audio/transcriptions \
  -F "file=@fixtures/jfk.wav" \
  -F "model=whisper-1" \
  -F "language=en"

# No language: TinyLID decides between Arabic and English
curl http://127.0.0.1:8178/v1/audio/transcriptions -F "file=@fixtures/ar_real.wav"

# Word timestamps
curl http://127.0.0.1:8178/v1/audio/transcriptions \
  -F "file=@fixtures/jfk.wav" -F "language=en" \
  -F "timestamp_granularities[]=word" -F "response_format=verbose_json"

# Subtitles
curl "http://127.0.0.1:8178/v1/audio/transcriptions" \
  -F "file=@fixtures/jfk.wav" -F "language=en" -F "response_format=srt"

# Streaming (server-sent events, one delta per recognised sentence)
curl -N http://127.0.0.1:8178/v1/audio/transcriptions \
  -F "file=@fixtures/ar_real.wav" -F "language=ar" -F "stream=true"
```

Send untrusted or shell-sensitive values with `--form-string` instead of `-F` so curl does not treat a
leading `@` or `<` as a file reference.

### PowerShell

```powershell
# With curl.exe (always available on Windows 10 1803+)
curl.exe http://127.0.0.1:8178/v1/audio/transcriptions `
  --form-string "file=@fixtures\ar_test.mp3" `
  --form-string "language=ar"

# With .NET, no curl needed
Add-Type -AssemblyName System.Net.Http
$c  = [System.Net.Http.HttpClient]::new()
$f  = [System.Net.Http.MultipartFormDataContent]::new()
$f.Add([System.Net.Http.ByteArrayContent]::new([System.IO.File]::ReadAllBytes("fixtures\jfk.wav")), "file", "jfk.wav")
$f.Add([System.Net.Http.StringContent]::new("en"), "language")
$r  = $c.PostAsync("http://127.0.0.1:8178/v1/audio/transcriptions", $f).Result
$r.Content.ReadAsStringAsync().Result | ConvertFrom-Json | Select-Object -ExpandProperty text
```

### Python (OpenAI SDK)

```python
from openai import OpenAI

client = OpenAI(base_url="http://127.0.0.1:8178/v1", api_key="not-needed")
with open("clip.mp3", "rb") as f:
    print(client.audio.transcriptions.create(model="tinyasr", file=f, language="ar").text)
```

### JSON request bodies

Some desktop clients post JSON instead of multipart. It reaches the same pipeline, so the language detection,
VAD, punctuation and model selection are identical; only the transport differs.

```powershell
$b64  = [Convert]::ToBase64String([IO.File]::ReadAllBytes("clip.wav"))
$body = '{"model":"whisper-1","language":"ar","file":"' + $b64 + '"}'
Invoke-RestMethod -Uri http://127.0.0.1:8178/v1/audio/transcriptions -Method Post `
  -ContentType 'application/json' -Body $body
```

The audio may be bare base64 or a `data:` URL, under any of these shapes:

```json
{"model":"whisper-1","input_audio":{"data":"UklGR...","format":"wav"}}
{"model":"whisper-1","language":"ar","file":"data:audio/wav;base64,UklGR..."}
{"model":"whisper-1","language":"ar","audio":"UklGR..."}
{"model":"whisper-1","file":{"filename":"clip.wav","data":"UklGR..."}}
{"request":{"model":"whisper-1","input":"UklGR..."}}
```

`input_audio` is the OpenAI realtime-style shape, and it is what the desktop client this server was debugged
against sends: `data` holds the base64 (or a data URL) and `format` names the container. That declaration is
honoured — it becomes the decoder's probe hint, ahead of anything a data URL implies. An unrecognised value is
dropped rather than guessed at, so the content is probed instead, exactly as it is for a multipart upload.

Accepted audio fields are `input_audio`, `file`, `audio`, `input`, `data`, `audio_data`, `file_data`, `base64`
and `pcm`, also one level under `request`, `body`, `parameters` or `params`. Keys are matched case-insensitively.
The container may also be declared beside the audio as `format`, `container`, `codec` or `mime_type`.

`Content-Type` is not trusted on its own: a body beginning with `{` or `[` is read as JSON whatever the header
says, including when the header is missing. No container this server decodes starts that way.

Everything else behaves as it does in multipart — `temperature` other than 0 is still rejected, `stream: true`
still emits SSE, and `response_format` still selects the reply. Malformed base64, malformed JSON, a body with
no audio field, and base64 that turns out not to be audio are each a `400` naming what was wrong.

Every non-multipart transcription request logs one line describing its shape — field names, value types and
lengths — without the audio, the prompt or any other content:

```
INFO  transcription request is JSON: content_type=application/json bytes=63360
      json object, 2 field(s) model=string="whisper-1" input_audio=object(keys=data,format)
```

That line is the tool for a client this server has not seen before: it shows the schema, never the recording.

## 5. Using it from a desktop AI client

Any client that lets you point an OpenAI-compatible base URL at a local server works:

| Client | What to enter |
|---|---|
| OpenAI Python/Node SDK | `base_url = "http://127.0.0.1:8178/v1"`, any non-empty `api_key` |
| LM Studio / Jan / anything with "local server" | the same base URL, model `tinyasr` |
| Chatbox, ChatWise, Open WebUI | set the API host to `http://127.0.0.1:8178` and the model to `tinyasr` or `whisper-1` |
| Obsidian / VS Code speech plugins | base URL `http://127.0.0.1:8178/v1`, model `whisper-1` |

Three things to know:

- **A client running on another machine** must use the LAN address, `http://192.0.2.50:8178/v1`. The
  loopback address only resolves on the machine running the server.
- **An API key is usually required by the client even when the server has none.** Leave `api_key` empty in
  `tinyasr.toml` and type any placeholder (`sk-local`) in the client, or set `server.api_key` and use the
  same value on both sides.
- **Some clients probe `/v1/models` or send `temperature`, `top_p` or a `seed`.** `/v1/models` is
  implemented. The sampling parameters are *rejected with a clear 400* rather than silently ignored,
  because the decoder is deterministic — see section 6. If a client insists on sending them, it is not
  talking to a sampling backend.

## 6. What is supported, and what is not

### Supported

| Feature | Status |
|---|---|
| `file` (multipart), a raw `audio/*` body, or a JSON body carrying base64 audio | yes — see below |
| `model` — `tinyasr`, `whisper-1`, `tinyasr-ar`, `tinyasr-en` | yes |
| `language` — explicit, or auto-detected | yes |
| `prompt` | yes, as decoder context biasing (`Transcription::set_context`), not as a text prefix |
| `response_format` — `json`, `text`, `verbose_json`, `srt`, `vtt` | yes |
| `timestamp_granularities` — `word`, `segment` | yes; word timings come from the runtime's real `Word` records |
| `stream` | yes — genuine incremental decoding, one SSE delta per recognised sentence |
| Audio containers | WAV/PCM/IEEE-float/ADPCM, FLAC, MP3, OGG/Vorbis, M4A (AAC, ALAC) |
| Sample rate and channels | any; resampled to 16 kHz mono, stereo mixed down |
| Punctuation and capitalisation | yes, produced by the ASR model itself |
| Paragraphing | yes, with TinyPAR |
| Concurrent requests | yes, bounded by `max_concurrency` |

### Not supported, and reported as such

These are rejected with an explicit `400` (or `415`) instead of being quietly ignored:

| Parameter | Why |
|---|---|
| `temperature` other than `0` | the decoder is deterministic (greedy or beam search); there is nothing to sample |
| `top_p`, `frequency_penalty`, `presence_penalty`, `seed` | no sampling to configure |
| `/v1/audio/translations` | the runtime transcribes; it does not translate |
| `response_format` outside the five above | only those five can be produced from real timings |
| `timestamp_granularities` entries other than `word`/`segment` | only those two exist in the runtime |

**WebM/Opus needs FFmpeg.** Symphonia — the pure-Rust decoder — has no Opus support, so `.webm` files are
handed to `ffmpeg` if it is on `PATH` (or named by `TINYASR_FFMPEG`), and answered with `415` if it is not.
Every other format is decoded in-process with no external tool.

**Timestamps are per word and per sentence, not per token**, and `avg_logprob`, `compression_ratio`,
`no_speech_prob` and `tokens` are reported as `0`/`[]` because the runtime does not expose them. They are
present so that clients parsing a standard `verbose_json` body do not break, and they are documented here
because they carry no information.

**One language per recording.** The runtime recognises a single language per pass. Auto-detection picks one
language for the whole file; a code-switched Arabic/English recording is transcribed by the Arabic model,
which keeps English technical terms in their Latin script when it recognises them.

## 7. Testing

`.\test-api.ps1` runs the whole suite against a live server and prints a pass/fail table. It uses the real
audio in `fixtures\`:

| File | Source |
|---|---|
| `ar_real.wav` (35.6 s) | Syrian Arabic speech with code-switching, real human recording — HuggingFace `RoberButros/syrian-arabic-tech-speech-with-code-switching` |
| `ar_mixed_real.wav` (32.7 s) | the same corpus, an Arabic/English mixed utterance |
| `jfk.wav` (11.0 s) | English, real human speech — the whisper.cpp sample set |
| `ar_test.mp3` (9.3 s) | Modern Standard Arabic, Google Translate TTS |
| `ar_test.{flac,ogg,m4a,webm}` | the same clip re-encoded with FFmpeg, to exercise each container |
| `stereo_48k.wav` | a 48 kHz stereo tone generated by FFmpeg, to check resampling and channel mixing |

The suite covers Arabic, English, automatic detection, code-switching, every response format, streaming
(it asserts that deltas really arrive one after another rather than all at the end), context biasing, every
container, JSON request bodies (base64, data URLs, nested forms and the errors around them), malformed
requests, silence, concurrency and a memory-stability loop.

Point it at another address with `-BaseUrl`, which is how the LAN binding was verified:

```powershell
.\test-api.ps1 -BaseUrl http://192.0.2.50:8178
```

Unit tests live with the code: `cargo test` checks the gzip decompressor against GNU gzip output and CRC-32
values, the multipart parser (including a binary payload with no line breaks at all), and the config
parser. `cargo test -- --ignored` runs the model-dependent ones, which need the real model files.

## 8. Benchmark

Run `.\server\target\release\tinyasr-server.exe --bench` to regenerate `BENCHMARK.txt` on your machine.

Numbers below were measured on the machine this was built on: **Intel Core i5-14600K** (20 logical CPUs),
**Windows 11 Pro** (build 26300), rustc 1.98.0, release profile with `lto = "thin"` and `codegen-units = 1`.
Regenerate them on your own hardware with `--bench`.

They are the standalone server's own baseline, taken before the desktop application existed and kept as a
reference point rather than a promise. Fresh measurements of the current build - including the streaming
dictation path, beam and thread sweeps, and the memory of all three processes together - are in
[docs/BENCHMARK.md](docs/BENCHMARK.md).

### Sizes

| Item | Size |
|---|---|
| `tinyasr-server.exe` | 4,761,088 bytes (4.5 MiB) |
| Models, compressed (5 files) | 71,218,798 bytes (67.9 MiB) |
| Model cache, uncompressed | 93,446,643 bytes (89.1 MiB) |
| **Total deployment** | **~72.4 MiB** (executable + compressed models) |

The cache is written on first start and can be deleted at any time; it is rebuilt in about a second.

### Startup and memory

| Measure | Value |
|---|---|
| Cold start to listening (both models + LID, from cache) | **373 ms** |
| Model loading (Arabic + English/Russian/Ukrainian) | 366 ms |
| TinyLID initialisation | 33 ms |
| Idle working set | **155 MiB** (149 MiB private) |
| Peak working set under load | **207 MiB** |
| Inference threads used | 8 (of 20 logical CPUs) |

Memory is bounded: a 15-minute upload at 16 kHz mono float costs about 55 MiB of decoded audio, which is
what `max_audio_seconds` guards.

### Transcription speed (RTF = compute time / audio length; below 1 is faster than the recording)

| File | Language | Audio | Decode | ASR | RTF |
|---|---|---|---|---|---|
| `ar_real.wav` | ar (auto-detect) | 35.6 s | 1 ms | 419 ms | **0.012** |
| `ar_mixed_real.wav` | ar | 32.7 s | 1 ms | 442 ms | **0.014** |
| `ar_test.mp3` | ar | 9.3 s | 3 ms | 146 ms | 0.016 |
| `ar_test.flac` | ar | 9.3 s | 2 ms | 145 ms | 0.016 |
| `ar_test.ogg` | ar | 9.3 s | 2 ms | 149 ms | 0.016 |
| `ar_test.m4a` | ar | 9.4 s | 2 ms | 149 ms | 0.016 |
| `ar_test.webm` | ar | 9.3 s | 33 ms | 149 ms | 0.016 |
| `jfk.wav` | en | 11.0 s | 0 ms | 174 ms | 0.016 |

Every container produces the same transcript, so the decode path is not the bottleneck: TinyPAR adds the
33 ms only where FFmpeg is involved.

### End-to-end HTTP latency (loopback, models warm)

| Request | Wall time | RTF |
|---|---|---|
| `ar_real.wav`, 35.6 s Arabic, auto-detect | **1.50 s** | 0.042 |
| `ar_mixed_real.wav`, 32.7 s code-switched | 0.51 s | 0.016 |
| `jfk.wav`, 11.0 s English | 0.16 s | 0.015 |

A 35.6 s Arabic request uses 1.84 s of CPU time over 1.50 s of wall time, so it engages roughly 1.2 cores
on average; the 8 inference threads are used in bursts inside the decoder.

### Concurrency and stability

| Measure | Value |
|---|---|
| 4 concurrent transcriptions | 4/4 correct, 367 ms total |
| Working-set growth over 6 repeated requests | **0 MiB** (identical output every time) |

### Verified vs unverified

Verified by real audio and real HTTP requests: Arabic, English, automatic language detection, Arabic/English
code-switching, all five response formats, streaming, word timestamps, context biasing, every listed
container, JSON request bodies, malformed requests, silence handling, concurrency and memory stability.

Measured but not exhaustively characterised: CPU utilisation (reported as an average over one request, not
a profile) and peak memory under sustained concurrent load.

Not verifiable with the models and fixtures at hand, and therefore **not claimed**: Russian and Ukrainian
accuracy (the models cover them but no fixture exercises them), dialect-specific Arabic accuracy beyond the
Levantine and MSA in the fixtures, and any GPU path (the runtime is CPU-only).

## 9. Limitations

- The Arabic model covers Modern Standard Arabic and several regional varieties; heavy dialects are
  recognised imperfectly. The English model also covers Russian and Ukrainian.
- Long recordings are transcribed in one streaming pass, so a 15-minute file takes about 15 minutes of CPU
  on the reference machine. There is no VAD-based segmentation of long files into independent chunks; the
  runtime's own sentence-level output is used.
- No GPU. The runtime is CPU-only; the architecture keeps model loading behind `engine.rs` so a backend
  could be added there without touching the HTTP layer.
- `max_concurrency` of 2 is a memory guard, not a throughput target: each transcription may use up to
  `models.threads` workers, so raising both multiplies CPU usage.
- Serving the LAN means no authentication and no TLS: `server.api_key` is empty, so anything that can reach
  port 8178 can transcribe, and every request is plain HTTP. On this machine the subnet-scoped firewall rule
  is installed but **not enforced**, because the `Public` profile that covers the Ethernet adapter is
  disabled — see section 2.
---

## 10. The desktop application

On top of this server sits a Windows desktop application: system-wide voice dictation with a floating
caption, a tray, and management of this server's lifecycle. It is a separate pair of binaries that talk to
each other over a loopback socket, and it does not change anything above.

```
build-desktop.ps1                build both halves
package-portable.ps1             produce dist\TinyASR-Desktop
```

The interface is C++20 and Qt 6 Widgets and draws nothing it is not told: the microphone, the recognizers,
the hotkeys, the text insertion, the settings and this server's lifecycle are all Rust. The HTTP API above
is unchanged by any of it — the same routes, the same clients, the same fixtures, and `test-api.ps1` still
passes 62/62 with the desktop application installed and running.

| document | what is in it |
|---|---|
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | why two processes, the control channel, the recognition path, the boundaries |
| [docs/TESTS.md](docs/TESTS.md) | every suite, what passed, and what has not been verified |
| [docs/BENCHMARK.md](docs/BENCHMARK.md) | measured start-up, memory, throughput, beam width and thread counts |
| [docs/MANUAL-CHECKLIST.md](docs/MANUAL-CHECKLIST.md) | the items that need a person with a microphone |
| [docs/LIMITATIONS.md](docs/LIMITATIONS.md) | what is missing, what was chosen, and what is carried knowingly |

Building it needs Visual Studio 2022 Build Tools with the C++ workload, CMake, Ninja, the Windows SDK,
Rust, and Qt 6.5 or later. All four build tools are found automatically; nothing is installed system-wide
by the build.
