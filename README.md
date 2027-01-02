# VoxType

**Fast, private, offline voice typing for Windows.** Real-time dictation powered by Rust, Qt 6, and
TinyASR, with Arabic and English support and an OpenAI-compatible API.

Press a shortcut anywhere, speak, and the words appear in the program you were already typing in. Nothing
leaves the machine: recognition runs on the CPU, the models are local, and there is no account, no cloud
and no telemetry. The same recognizers are exposed to other programs as an OpenAI-compatible HTTP server
that runs whether or not the window is open.

| | |
|---|---|
| **Platform** | Windows 10/11 x64. Portable, nothing installed system-wide. |
| **Languages** | Arabic, English, Russian, Ukrainian — or automatic detection over the speech itself. |
| **Speed** | Roughly 40–79× faster than the audio on an Intel Core i5-14600K. |
| **Size** | 98.6 MB as a portable folder, of which 68 MB is the recognizers. |
| **Licence** | Source-available, `LicenseRef-Apache-2.0NA-Strict-1.1.471` — not OSI-approved open source. Built on [TinyASR](https://github.com/dkaraush/tinyasr) (Apache-2.0) and Qt 6 (LGPL-3.0). |

![The dictation window](docs/images/dictation.png)

## What it does

**Type as you speak.** Focus a text field, press `Ctrl + Alt + Space`, and each sentence is typed into
that field as it is recognised — not after you stop. The window never has to be in front, and the
indicator below is the only thing that appears on screen:

![The recording indicator](docs/images/indicator.png)

It is a pill, not a panel: a microphone and the live level, no transcription window, no focus, no click
capture, and it disappears when the recording ends. The main application stays in the tray, and the HTTP
server keeps serving other programs the whole time.

Escape cancels, and cancelling takes the words back out of the document rather than leaving them behind.

**An OpenAI-compatible API, unchanged.** `tinyasr-server.exe` answers `POST /v1/audio/transcriptions`
with multipart uploads, raw audio, JSON Base64, data URLs and the `input_audio` shape that OpenAI clients
send. The interface starts, stops and restarts it, shows its real status, and never disturbs it when you
start or stop dictating. The full contract is in [docs/API.md](docs/API.md).

## Install

Download the portable release, unzip it anywhere, and run `VoxType.exe`. Nothing else is needed: the
interface, the backend it drives, the HTTP server, the Qt runtime and the recognizers are all in the
folder.

```
VoxType\
  VoxType.exe           the window, the tray and the recording indicator
  tinyasr-backend.exe   microphone capture, recognition, hotkeys, text insertion, server control
  tinyasr-server.exe    the same engine behind the OpenAI-compatible HTTP API
  tinyasr.toml          one configuration, read by both the server and the desktop backend
  models\               the recognizers, compressed
  licences\             the custom licence, the third-party notices and Qt's component list
```

The first recording inflates the recognizers into `cache\`, which adds 55 MB of working files and costs
about a second. Delete `cache\` any time to reclaim it.

**Starting with Windows** is a setting in the application, and writes one value under
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`. No service, no scheduled task, no elevation.

## Using it

| | |
|---|---|
| `Ctrl + Alt + Space` | start dictating; press again to stop |
| `Escape` | cancel the recording and take the typed words back |
| `Alt + 1` … `Alt + 5` | switch pages when the window is open |

The shortcut, the cancel key, the microphone, the language and the recording mode are all configurable in
**Settings**. The shortcut field reads the keys you press rather than the letters you type, so setting a
new chord is a press and not a spelling; `Escape` leaves it unchanged. `Ctrl + Alt + Space` is a toggle by
default; push-to-talk records only while the shortcut is held.

**Output** has four modes:

| Mode | What happens |
|---|---|
| **Type as you speak** *(default)* | each sentence is typed into the field you were in, as it is recognised |
| **Type when the recording stops** | the finished text is typed once, at the end |
| **Paste with the clipboard** | pasted, and your previous clipboard contents are put back afterwards |
| **Show it here only** | nothing is typed; the text appears in the window to copy |

Live insertion never duplicates a word and never deletes text that was already there. If the window you
were typing in changes while you are speaking, insertion stops and the text is handed to you to copy —
typing the rest into whatever window you moved to would be worse. It never presses Enter, so it never
submits a message by accident.

## Configuration

Two files, both plain text, both optional in every key:

- **`tinyasr.toml`** — the server and the backend share it, so dictation and the API can never disagree
  about which models exist. Bind address, port, API key, size and concurrency limits, thread count.
- **`%LOCALAPPDATA%\TinyASRDesktop\settings.json`** — everything the desktop application keeps: the
  shortcut, the microphone, the output mode, VAD thresholds, the theme. Written by the application;
  [`docs/settings.example.json`](docs/settings.example.json) documents every key at its default.

### The API

The server listens on port 8178. Bind it to `127.0.0.1` to keep it to this machine, or `0.0.0.0` to serve
the local network:

```powershell
curl.exe -F "file=@speech.wav" -F "model=tinyasr-ar" http://127.0.0.1:8178/v1/audio/transcriptions
```

Authentication is off by default and reported as such in the interface. Set an API key in
`tinyasr.toml` and requests need `Authorization: Bearer <key>`. The interface shows the real firewall
state for the port rather than assuming it, and changing it is never done automatically.

## Architecture

Two processes, and the split is absolute.

```
VoxType.exe  (C++20 / Qt 6 Widgets)   presentation only
    │  window, tray, indicator, waveform, themes, RTL text, controls
    │
    └── loopback TCP, length-prefixed JSON, token authenticated
            │
tinyasr-backend.exe  (Rust)           every behaviour
    microphone capture (waveIn), streaming recognition, language detection,
    hotkeys, recording lifecycle, text insertion, target verification,
    server supervision, settings, metrics, autostart, single instance
            │
tinyasr-server.exe  (Rust)            the same engine behind the HTTP API
```

The interface holds no application logic: it renders state the backend reports and posts the events the
user generates. Nothing is decided twice, no model is loaded twice, and the recognition path never passes
through Qt. The backend drives the same streaming session the official TinyASR web demo uses — one
persistent session per recording, 40 ms frames in, incremental text out — so a partial is the model's own
answer about the audio heard so far rather than a re-transcription of everything.

Full detail, including why the control channel is what it is: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Performance

Measured on an Intel Core i5-14600K, Windows 11, with the models already inflated. Median and P95 over
repeated runs; nothing here is extrapolated.

| | |
|---|---|
| Cold start to listening | 416–458 ms median |
| Transcription speed | RTF 0.0126–0.0249 — **40× to 79× faster than the audio** |
| Interface memory | 75 MB |
| Backend memory | 14 MB idle, 104 MB with a recognizer loaded |
| Server memory | 175 MB at rest, 246 MB peak under four concurrent requests |
| Leak check | 0 MB working-set growth over six repeated recordings |

Beam search 1 versus 4 was measured directly: beam 1 is 10–35% faster and produced an **identical
transcript on 8 of 9 clips**, the ninth differing by one Arabic letter. Thread counts between 4 and 16 were
indistinguishable inside a 9–17% run-to-run band; 2 threads was clearly worse.

The full report, with the method and the noise: [docs/BENCHMARK.md](docs/BENCHMARK.md).

## Building it

The recognition runtime lives in a Git submodule pinned to
[TinyASR](https://github.com/dkaraush/tinyasr), so a clone has to bring it too:

```powershell
git clone --recursive https://github.com/Tyosx/TinyASR-VoxType.git
```

If you already cloned without `--recursive`, `git submodule update --init --recursive` fetches it. The
build says so itself and stops with that instruction rather than failing with a missing-crate error.

Then, with the Visual Studio 2022 Build Tools (MSVC x64), the Windows SDK, Rust, CMake, Ninja and Qt
6.8.3 installed. Every command is reproducible; the scripts clear the console and print only what matters.

```powershell
.\build-desktop.ps1        # the backend and the interface
.\package-portable.ps1     # the portable folder in dist\VoxType
.\test-api.ps1             # the HTTP API regression suite
```

`build-desktop.ps1 -SkipFrontend` builds only the Rust backend, and `-Dev` builds a debug interface.

Qt is looked for under `.deps\qt\6.8.3\msvc2022_64`; pass `-QtDir` to point the build somewhere else.
None of this is needed to *run* the application — the portable release carries every binary and works
with no Git, no submodule and no toolchain on the machine.

## Testing

| Suite | Result |
|---|---|
| HTTP API regression | 61 passed, 0 failed, 1 skipped |
| Runtime unit tests | 32 passed, plus 2 doctests |
| Server unit tests | 19 passed, 3 ignored (they need the real models) |
| Desktop backend unit tests | 42 passed |
| Desktop functional checks | 17 passed, against the packaged application |

What each suite covers, and which behaviours can only be checked by a person at a keyboard:
[docs/TESTS.md](docs/TESTS.md) and [docs/MANUAL-CHECKLIST.md](docs/MANUAL-CHECKLIST.md).

## Known limitations

Read [docs/LIMITATIONS.md](docs/LIMITATIONS.md) before relying on any of this. It records what has been
verified by a machine, what has only been verified by reading the code, and what needs a human speaking
into a microphone to confirm — which is most of the interactive behaviour.

## Licence

VoxType's own code is **source-available**, not OSI-approved open source. It is licensed under a custom
text that reproduces the Apache License 2.0 verbatim and adds the **NA-STRICT-1.1.471** addendum, so it
must never be described as plain Apache-2.0:

```
SPDX-License-Identifier: LicenseRef-Apache-2.0NA-Strict-1.1.471
```

The complete text is [LICENSE](LICENSE). Read the addendum before reusing any of this code: Sections 2
and 3 condition the grant on the project not using an Anthropic product or service, and §10.1 records
that the combined text is a custom licence rather than the standard one. The addendum also states plainly
that it is a contractual restriction, not a technical access control.

It applies **only to the code VoxType itself adds**, and to nothing it links:

| Component | Licence |
|---|---|
| VoxType's own code — `server/`, `desktop/`, `frontend/`, the build scripts, `docs/` | `LicenseRef-Apache-2.0NA-Strict-1.1.471` |
| [TinyASR](https://github.com/dkaraush/tinyasr) — the recognition runtime and its models | Apache-2.0 |
| Qt 6.8.3 | `LicenseRef-Qt-Commercial OR LGPL-3.0-only OR GPL-2.0-only OR GPL-3.0-only`; used under LGPL-3.0 |
| Silero VAD (`silero_vad.onnx`) | its own licence, redistributed unchanged inside the TinyASR model set |

[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) records what is used, under what terms, how the Qt
obligations are met, and why the two licences do not collide.