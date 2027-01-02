# TinyASR Desktop — architecture

What was built, why it is shaped this way, and where the boundaries are. Measurements live in
[BENCHMARK.md](BENCHMARK.md), what has and has not been verified in [TESTS.md](TESTS.md), and what is
known to be missing in [LIMITATIONS.md](LIMITATIONS.md).

Reference machine for everything below: Intel Core i5-14600K (14 cores / 20 logical), Windows 11 Pro
build 26300, 1920x1080 at 200% scaling.

---

## 1. The shape of it

Two processes, and one rule that decides what goes in which.

```
  +-------------------------------------+          +--------------------------------------+
  |  TinyASR-Desktop.exe      (C++/Qt)  |          |  tinyasr-backend.exe       (Rust)    |
  |                                     |          |                                      |
  |  the window, the tray, the overlay  |  TCP     |  microphone capture                 |
  |  the waveform, the stylesheets      |<-------->|  the streaming recognition session   |
  |  mouse and key events               |  loopback|  hotkeys, active-window detection    |
  |  nothing else                       |          |  text insertion, clipboard            |
  |                                     |          |  settings, logging, metrics           |
  |                                     |          |  the HTTP server's whole lifecycle    |
  +-------------------------------------+          +-------------------+------------------+
                                                                       |
                                                                       | child process
                                                                       v
                                                       +---------------------------- ---+
                                                       |  tinyasr-server.exe   (Rust)   |
                                                       |  the OpenAI-compatible HTTP API|
                                                       +---------------------------------+
```

**C++ and Qt are the presentation layer and nothing else.** They draw what they are told, forward what the
user does, and hold no application state of their own. Everything that decides, measures, captures,
recognises, inserts or persists lives in Rust. That is not a style preference: it is what lets the same
backend serve a second frontend, and it is what keeps the HTTP server's behaviour identical whether or
not the interface is running.

The interface never calls into the runtime. It cannot load a model, cannot open the microphone, cannot
decide what language to use. Ask it for state and it gets state.

## 2. Why two processes and not a library

The alternatives were measured against three things: what a fault in one costs the other, how the two are
started and stopped, and whether the inference engine ends up loaded twice.

| | Qt links a Rust static library | Two processes over a socket | Reuse the HTTP server as the only engine |
|---|---|---|---|
| A crash in recognition | takes the window with it | the interface restarts the backend and says so | takes every HTTP client with it |
| Starting and stopping | process lifetime is the app's | each is started, watched and stopped on its own terms | the server would have to outlive the window |
| The engine loaded twice | no | no | no |
| Latency added | none | loopback TCP, sub-millisecond for the frames that matter | one HTTP request per chunk |

Two processes won. The cost is a control channel; what it buys is failure isolation and the ability to
restart the backend without touching the window — which is exactly what happened during development, when
a segmentation fault in the capture path was turned into a restart instead of a dead application.

The third option was rejected because dictation needs a *streaming session* — one persistent recognition
run per recording — and an HTTP request per microphone chunk would mean re-transcribing the whole
recording for every partial, which is the thing the official web demo does not do.

## 3. The control channel

`desktop/src/channel.rs`. A loopback TCP listener, and length-prefixed JSON frames: a `u32` little-endian
length, then the UTF-8 body. No protobuf, no shared memory, no COM.

- **Authentication.** The interface generates a token, writes it to
  `%LOCALAPPDATA%\TinyASRDesktop\handshake.json`, and starts the backend with `--handshake <that file>`.
  The backend reads it, binds the listener, and rewrites the file with the port, the token and its pid.
  A peer that connects without the token is accepted and then ignored: it is not trusted, and it gets no
  events. The token is never written to a log.
- **Multiple peers.** The interface and anything else — a test harness, for example — can be connected at
  the same time. Commands go to every peer; events are broadcast to all of them. `desktop_check.py` in
  `.scratch/` is a second peer, which is how the functional checks run against the real backend.
- **Single instance.** The backend writes `%LOCALAPPDATA%\TinyASRDesktop\instance.json` before it starts
  accepting, and removes it on the way out. A second copy reads it, checks the pid is alive, connects and
  asks the running one to show itself, then exits.

The protocol is deliberately small: `state`, `settings`, `settings.set`, `mics.list`, `network.info`,
`models.info`, `dictation.start|stop|cancel|toggle`, `server.start|stop|restart`, and the event stream
(`hello`, `state`, `level`, `partial`, `committed`, `language`, `final`, `metrics`, `error`).

## 4. The recognition path

`desktop/src/stream.rs` drives `runtime/src/session.rs` — the same worker the official web demo runs,
ported to Rust — rather than a second recogniser. One recording is one session:

- Microphone audio arrives as 40 ms frames of 640 samples at 16 kHz mono (`desktop/src/mic.rs`).
- Each frame goes into `Session::push`. Out comes `Event::Partial`, `Event::Commit`, `Event::Replace` and
  `Event::Eou`, which become `partial` and `committed` frames.
- Nothing is re-transcribed from the beginning. A partial is the model's answer about the audio heard so
  far, not the result of running the whole recording again.
- No WAV header, no Base64, no HTTP and no second model instance are involved anywhere in this path.

Language handling follows the demo: tinylid runs on a fixed schedule (`LID_AT`, copied from the demo's own
thresholds), and when the answer is sure enough and points at another model, the session is dropped and
the audio recorded so far is replayed into a new one. Audio is therefore kept for the length of a
recording — that is what makes a mid-sentence switch possible at all.

**Provisional and final are never conflated.** A `partial` frame carries `provisional: true`; the
interface shows it in a separate line, and hides it the moment a `committed` frame arrives. There is no
simulated streaming anywhere: if the model has not said anything, the line is empty.

## 5. Capture, and the bug that shaped it

`waveIn` rather than WASAPI directly: the device is opened at the highest rate it reports support for and
every rate is resampled in Rust with the demo's own resampler (a three-tap average when decimating, then
linear interpolation onto the 16 kHz grid, carrying the last raw sample, the last smoothed sample and the
fractional grid position across block boundaries).

The device is opened only while a recording runs. **Nothing samples the microphone when dictation is
idle** — that was an explicit requirement, and `Capture::start` is called from the recording thread and
dropped when it ends.

Capture buffers are `Box`ed, and that is not decoration. `waveInAddBuffer` does not copy the header: the
driver keeps the pointer and hands it back when the buffer is full. Handing it the address of a local that
a `Vec` then moved left the driver pointing at dead stack, and the first buffer to come back faulted the
process a few hundred milliseconds into every recording. `mic.rs` carries the note, and
`capture_keeps_delivering_after_the_first_buffer` is the test that would have caught it.

## 6. Text insertion

`desktop/src/typer.rs`. `SendInput` with `KEYEVENTF_UNICODE`, which is the only method that types into
every target without depending on the target being an UI Automation document: Claude Desktop, Codex
Desktop, browsers, VS Code, Notepad and standard Windows input controls.

- The target window is captured **before** the text is produced, while the user is still looking at the
  application they were in — by the time recognition finishes they may be anywhere.
- The clipboard is saved and restored when a paste is used, and a paste is only used when typing is not
  available. Clipboard changes the user makes during the insertion are not overwritten.
- Nothing is ever typed twice: a recording delivers exactly one `final`.
- **Enter is never pressed.** A dictation inserts text; it does not submit anything.
- An elevated target cannot be typed into from a non-elevated process. That is a Windows protection and
  it is not bypassed — the text is shown and offered for copying instead, and the `final` frame says why.

The four output modes are `insert`, `clipboard`, `preview` and `live`; `preview` shows the text and types
nothing, which is also how the automated checks run without disturbing the desktop.

## 7. The HTTP server's lifecycle

`desktop/src/serverctl.rs` supervises `tinyasr-server.exe` as a child, found beside the application with
`find_upward`. It starts, stops, restarts and health-checks it, and it **verifies process identity before
it signals anything**: a server the backend did not start is reported as `state: external` and left alone,
so a server the user started themselves is never killed by the interface.

Starting and stopping dictation never touches the server. Closing the window never touches it either —
the window minimises to the tray and the server keeps serving, because an external client mid-request is
the reason the two are separate processes.

## 8. What is measured rather than assumed

The interface shows only what the backend measured. `metrics` frames carry the backend's working set from
`GetProcessMemoryInfo`, its CPU from `GetProcessTimes` divided by a real elapsed interval, and the same
for the server when the backend owns it. Combined memory is the sum of the two, and where they share a
process that is stated rather than double-counted.

A metric with no measurement behind it is reported as zero and labelled, not estimated. The firewall page
reads the three profiles through `NetConnectionProfile`; a profile that cannot be read is shown as unknown.

## 9. Failure handling

`desktop/src/trace.rs` exists because a GUI process has no console and a segmentation fault leaves
nothing. It installs an unhandled-exception filter and a panic hook, and writes the exception record —
code, faulting address, the module and offset it landed in, and the thread — together with a ring of what
every thread was doing immediately beforehand, to `%LOCALAPPDATA%\TinyASRDesktop\crash.log` (or
`panic.log`). The cost while nothing is wrong is two atomic stores and no allocation.

It found the capture bug in one run, and it is the reason that diagnosis took minutes rather than days.

## 10. Boundaries that are deliberate

- The interface holds no settings. Every control pushes to `settings.set` and every page is filled from
  `settings`; the backend persists to `%LOCALAPPDATA%\TinyASRDesktop\settings.json`.
- No telemetry, no cloud, no account. Nothing leaves the machine except what the user's own HTTP clients
  send to it.
- Audio is not retained. It lives in memory for the length of a recording and is dropped when it ends.
- The backend never logs audio, Base64 payloads, API keys, authorization headers or transcription content.