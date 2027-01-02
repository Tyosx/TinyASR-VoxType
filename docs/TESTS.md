# Test report

What has actually been run, what passed, and what is still waiting for a person. Every number here comes
from a run that happened on the machine described in [ARCHITECTURE.md](ARCHITECTURE.md); nothing is
estimated, and anything not run is listed as unverified rather than left out.

## Summary

| suite | what it covers | result |
|---|---|---|
| `test-api.ps1` | the OpenAI-compatible HTTP API, end to end against a running server | **61 passed, 0 failed, 1 skipped** |
| `cargo test` in `server/` | the server's own units | **19 passed, 0 failed, 3 ignored** |
| `cargo test` in `runtime/` | the recognition runtime | **32 passed, 0 failed** (+2 doctests) |
| `cargo test` in `desktop/` | the desktop backend | **42 passed, 0 failed, 1 ignored** |
| `.scratch/desktop_check.py` | the desktop backend's behaviour over the control channel | **17 passed, 0 failed** |

The three ignored server tests need a fixture or a network condition the suite does not set up; they are
ignored on purpose and were not counted as passing.

## 1. The HTTP API — 62 checks

Run with `.\test-api.ps1` against a server started by `.\start.ps1`. This is the regression guard for the
external client: everything below passed both before the desktop application was built and after.

### The test audio is not redistributed

The suite reads real recordings from `fixtures\`, and that folder is deliberately **not** in the
repository. Every file's redistribution rights were checked before publication and none could be
confirmed:

| Fixture | Where it came from | Why it stays out |
|---|---|---|
| `ar_real.wav`, `ar_mixed_real.wav`, `cs_meta.csv` | HuggingFace `RoberButros/syrian-arabic-tech-speech-with-code-switching` | the dataset declares no licence — no `license` tag and no card data — so all rights stay with the rights holder |
| `ar_test.mp3` and its `.wav`/`.flac`/`.ogg`/`.m4a`/`.webm` re-encodings | Google's Translate TTS endpoint | an undocumented endpoint that grants nothing for redistributing what it returns |
| `jfk.wav` | the `samples/` folder of ggml-org/whisper.cpp | that folder ships the file with no stated terms, and it is not among the files `make samples` downloads |
| `stereo_48k.wav` | generated locally with FFmpeg | the one file with no third-party content — held back so the folder is all or nothing |

A clone therefore has to supply its own audio before this suite will run; without it `test-api.ps1` says
so and stops rather than failing sixty times. Provenance for each file is recorded in
[API.md §7](API.md).

Formats and encodings: multipart/form-data, raw audio bodies, JSON with Base64, JSON with a data URL,
nested `audio` objects, a bare Base64 string, and the `input_audio` shape
`{"model":"whisper-1","input_audio":{"data":"...","format":"wav"}}`.

Containers: WAV, MP3, FLAC, OGG, M4A, WebM, and a 48 kHz stereo file.

Response shapes: JSON, `text`, `srt`, `vtt`, `verbose_json` with word timestamps, and streaming as
server-sent events.

Rejections, each checked to be a clear message rather than a crash: a malformed JSON body, a malformed
Base64 field, a body with no audio, an unsupported `temperature`, a missing `Content-Type`.

Load and stability: four concurrent transcriptions all correct, repeated requests producing identical
output, and working-set growth of 0 MB over six runs.

## 2. The desktop backend — 42 checks

`cargo test --release` in `desktop/`. The ones written because of a defect found in measurement rather
than in reading are worth naming, because they are the ones that would have caught the bugs they cover:

- `capture_keeps_delivering_after_the_first_buffer` — a recording must still be delivering audio after
  the first capture buffer's worth. Written after the segmentation fault described below.
- `the_entry_names_the_interface_not_the_backend` — the Start-with-Windows registry entry must point at
  `VoxType.exe`. It used to point at the headless backend, which would have opened a process with
  no window on every sign-in.
- `a_fault_address_resolves_to_a_loaded_module` and `a_phase_is_recorded_and_read_back` — the crash
  record's own machinery.
- `the_three_firewall_profiles_are_always_reported`, `lan_urls_follow_the_bind_address`,
  `a_missing_rule_reads_as_missing_not_as_unknown` — the network page reports what Windows says.

## 3. The desktop application — 17 checks

`.scratch/desktop_check.py` connects to the running backend as a second peer on the control channel —
the same channel the interface uses — and drives it. It runs against the packaged application.

```
state answers                                 ok
the interface version is reported             ok   1.0.0
the server status is present                  ok   external
microphones enumerate                         ok   9 device(s)
the network picture answers                   ok
the firewall is read, not assumed             ok   {"Domain": true, "Private": false, "Public": false}
the LAN address is found                      ok   192.0.2.50
the recognizers are listed                    ok   tinyasr-ar, tinyasr-en
settings answer                               ok
an unknown action is refused                  ok
an out-of-range setting is refused            ok
dictation starts                              ok   1 state frame(s)
the microphone reports levels                 ok   61 level frame(s)
dictation ends with a final result            ok   1 final frame(s)
the final result names how it was inserted    ok   shown
the interface goes back to idle               ok
a raw audio upload transcribes                ok   <Arabic text, correctly recognised>
```

Read what this does and does not prove. It proves the backend answers, enumerates the real devices,
reads the real firewall, runs a full recording lifecycle without faulting, and transcribes real audio
through the HTTP API correctly.

It does **not** prove the desktop behaves correctly for a person. The recording in that run captured the
room, which was silent, so the final text was empty — the pipeline ran and produced nothing because there
was nothing to transcribe. Recognising a voice, the overlay, the hotkeys and the text insertion into real
applications are in [MANUAL-CHECKLIST.md](MANUAL-CHECKLIST.md) and have **not** been verified.

## 4. A defect the automated checks found

Worth recording, because it is the reason the crash record exists.

Every recording faulted the backend a few hundred milliseconds in: `c0000005` inside `ucrtbase.dll`, no
panic message, no stack, and Windows reporting only the DLL. A crash filter and a phase ring were added
(`desktop/src/trace.rs`), which put it in one run:

```
code=0xc0000005 at ucrtbase.dll+0xee4b3, reading 0x60
thread 27952 was in `mic:callback-send`
```

The capture code had handed `waveInAddBuffer` the address of a `WAVEHDR` that a `Vec::push` then moved.
The driver kept that pointer, and when the buffer came back the callback read `lpData` out of dead stack.
Buffers are `Box`ed now, the close order in `Capture::stop` was corrected so the driver is told the
capture is over *before* it is reset, and the regression test above covers it.

## 5. What is not covered by anything automated

- **A voice.** Every automatic run captured a silent room. Arabic and English recognition *of speech* —
  including the mid-recording language switch — is unverified on this build.
- **The overlay.** Never rendered on screen in an automated run: it does not steal focus, it follows the
  right monitor, and it renders Arabic bidirectional text correctly are all manual items.
- **Global hotkeys.** `RegisterHotKey` is exercised by the backend's own tests only in parsing; whether
  the chord actually arrives, and what happens when another application owns it, is manual.
- **Text insertion into real applications.** Claude Desktop, browsers, VS Code, elevated targets, and
  clipboard preservation are manual.
- **Tray behaviour across an Explorer restart**, and Start-with-Windows after a reboot.
- **Multi-monitor and DPI scaling** at anything other than the 200% of the reference machine.
- **The official web demo comparison.** Section 6 of the specification asks for a side-by-side
  measurement against `web/index.html` with identical recordings. That needs a human speaking into a
  microphone while both are running; the desktop-side numbers that can be measured without one are in
  [BENCHMARK.md](BENCHMARK.md), and the comparison itself is a manual item.

## 6. Reproducing all of it

```powershell
.\build-desktop.ps1                 # backend and interface
.\package-portable.ps1              # the portable package in .\dist
.\start.ps1                         # the HTTP server
.\test-api.ps1                      # the 62 API checks
cargo test --release                # in server\, runtime\ and desktop\
```

The desktop checks need the interface running:

```powershell
Start-Process .\dist\TinyASR-Desktop\TinyASR-Desktop.exe
python -I .scratch\desktop_check.py
```