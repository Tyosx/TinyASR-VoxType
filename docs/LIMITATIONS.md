# Known limitations

Everything here is a real limit of the current build, stated plainly. Some are design decisions with a
reason; some are defects that were found and are being carried knowingly; some are simply not done. Each
says which.

## 1. Found, measured, and carried

### The window opens too small on a high-DPI display

On the reference machine — 1920x1080 at 200% scaling — the interface opens at 1266x911 physical pixels, and
the Dictation and Settings pages are wider than that, so they scroll sideways. At 1600 px wide the same
pages lay out correctly, so this is a sizing problem and not a layout one.

The interface asks Qt for a window sized from `QScreen::availableGeometry()`, which on this machine reports
1920x1032 with a device pixel ratio of 2, and the window lands at the same size whether the request is
1100x720 or 1400x900 — so something below the resize call is fixing it. That was measured but not chased
down. The horizontal scrollbar works, nothing is lost, and maximising fixes it, but it is not polished.

**What would fix it**: establish why the requested size is not honoured, or make every page fit 470 logical
pixels. Both are known; neither is done.

### The language switch is wired correctly but has never heard a voice

`stream.rs` runs one recognition session per language and replays the audio recorded so far into a new
session when tinylid is sure enough to switch. The replay path was dead until this build — the inner loop's
`continue` restarted the same session instead of reopening one in the new language — and it is fixed, with
the committed text cleared so the replayed words are not said twice.

It has not been exercised with speech, because every automated recording in this build captured a silent
room. **Treat mid-recording language switching as unverified**, not as working. Checklist item 3.5.

### A configuration failure is reported inside a successful answer

`models.info` answers `ok: true` with `{"error": "..."}` in its data when the configuration cannot be read,
instead of failing the call. A client that reads the list sees an empty one. The interface shows nothing
useful in that case. It is cosmetic and it is wrong; the fix is to let the error propagate.

## 2. Chosen, with a reason

### Beam width defaults to 4 although beam 1 measured faster

On the nine fixtures, beam 1 was 10% to 35% faster and produced **identical text on eight of them**; the
ninth differed by one letter. Beam 4 is the runtime's own default and is kept as the default, so a
recording that is genuinely hard gets the wider search. [BENCHMARK.md](BENCHMARK.md) section 5 has the
numbers. Changing `models.beam` in `tinyasr.toml`, or `server.beam` in the settings, is all it takes.

### `waveIn`, not WASAPI

Capture uses the waveform-audio API rather than WASAPI directly. It needs no COM, no event loop and no
format negotiation, and since Vista the waveIn service is itself a WASAPI shared-engine client, so the
audio path is the same one. The cost is that the device's own sample rate has to be probed from a fixed
list of candidates rather than asked for. It works on every rate tested; a device with an exotic rate would
be opened at the closest one it answers to.

### The whole recording is kept in memory

Everything heard is held for the length of the recording, because that is what makes a mid-sentence
language switch possible at all — the audio has to be replayed into the new session. It is bounded by
`dictation.vad.max_seconds` and is dropped when the recording ends. Audio is never written to disk.

### Text insertion does not defeat Windows

An elevated application cannot be typed into from a non-elevated process, and that protection is not
bypassed: the text is shown, offered for copying, and the reason is reported. `SendInput` with
`KEYEVENTF_UNICODE` is used because it reaches every target without depending on the target exposing an
accessibility document; the cost is that a target which ignores synthetic input is not detected, and the
user sees nothing happen.

### The LAN is served without authentication or TLS by default

`server.api_key` is empty unless it is set, and the HTTP server is plain HTTP. Anything that can reach
port 8178 can transcribe. That is the configuration the working LAN setup needs, so it is the default —
but it is a default, and both knobs exist.

## 3. Not done

### No comparison against the official web demo

The specification asks for identical recordings run through `web/index.html` and through this application,
with median and P95 for hotkey-to-recording latency, time to first partial, time to first visible word,
partial update intervals, end-of-speech-to-final latency, insertion latency, CPU, RAM, real-time factor and
accuracy on both sides. **None of that comparative measurement has been made.** It needs a person speaking
into a microphone while both run. The desktop-side numbers exist and are in [BENCHMARK.md](BENCHMARK.md);
no claim of superiority over the demo is made anywhere in this repository.

### No voice has been recognised by this build

Every automated run captured a silent room. The pipeline is proven to run — levels arrive, frames are fed,
a session is opened, a final is delivered — and the HTTP path transcribes real Arabic fixtures correctly.
But *dictation of speech* has not been observed end to end. Checklist sections 3 to 5.

### Interactive desktop behaviour is unverified

The tray across an Explorer restart, the overlay's focus behaviour and its multi-monitor and DPI handling,
the global hotkey actually arriving, text insertion into real applications, clipboard preservation, and
single-instance across a hard kill: all implemented, none verified by a person. They are the checklist.

### No GPU

The runtime is CPU-only. The architecture keeps model loading behind `engine.rs`, so a backend could be
added there without touching the HTTP layer or the desktop backend.

### Dictation offers three languages, the models cover more

The interface offers Automatic, `ar` and `en`. The English model also serves Russian and Ukrainian and the
HTTP API will transcribe them; the desktop's language selection does not expose them yet, because the
settings validator accepts only the three.

### Windows only

The backend is written against the Win32 API directly — hotkeys, capture, insertion, the tray, the firewall
read. There is no portability layer and none is planned.

## 4. Where to look when something is wrong

`%LOCALAPPDATA%\TinyASRDesktop\` holds everything the application will tell you about itself:

| file | what it is |
|---|---|
| `settings.json` | the persisted settings, written on the first change |
| `instance.json` | the running backend's port, token and pid; removed when it exits |
| `handshake.json` | how the interface and the backend found each other |
| `crash.log` | the last fault: exception code, address, module, offset, and what every thread was doing |
| `panic.log` | the last panic, for the same reason |

`crash.log` and `panic.log` are overwritten by the next crash. Attach either to a bug report before it is
lost — a segmentation fault in a GUI application leaves nothing else behind.