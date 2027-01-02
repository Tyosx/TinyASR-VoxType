# Manual verification checklist

Everything here needs a person: a microphone with a voice in the room, a keyboard, a mouse, and the
ability to watch a screen. None of it can be driven from a test harness, and none of it is claimed as
passed until someone has done it and ticked the box.

The automated results are in [TESTS.md](TESTS.md). Read that first: it says what *is* verified, and this
file is the rest.

Work through it in order. Each item says what to do and what a pass looks like. **If an item fails, note
what actually happened** — the difference between "the overlay did not appear" and "the overlay appeared
on the wrong monitor" is the whole diagnosis.

---

## 1. Starting up

- [ ] Double-click `TinyASR-Desktop.exe` from Explorer. No console window appears, the window opens, and
      within a few seconds the status pill reads **Ready**.
- [ ] A microphone icon appears in the tray. Hovering it shows the application's name.
- [ ] Double-click it a second time while the first is running. The second copy closes and the first one
      comes to the front. Nothing else starts.
- [ ] Close the window. It goes to the tray, and the process is still running.
- [ ] **With the window closed**, open `http://127.0.0.1:8178/health` in a browser. It still answers — the
      HTTP server outlives the window.
- [ ] Right-click the tray icon and choose **Exit**. Both processes end; the tray icon disappears.

## 2. The tray menu

- [ ] Every entry is present and works: Open application, Start/stop dictation, Start/stop/restart API
      server, Copy local API URL, Copy LAN API URL, Settings, Exit.
- [ ] **Copy local API URL** then paste into Notepad: `http://127.0.0.1:8178`.
- [ ] **Copy LAN API URL** then paste: `http://<this machine's LAN address>:8178`.
- [ ] The tray icon's appearance changes between Ready, Recording, Processing, Server running, Server
      stopped and Error. Start a recording and watch it change.
- [ ] **Restart Explorer** (Task Manager → Windows Explorer → Restart). The icon comes back on its own,
      and clicking it opens the application.

## 3. Dictation, with a real voice

- [ ] Press `Ctrl+Alt+Space`. Recording starts **immediately** — the overlay appears and the pill changes
      before you have spoken.
- [ ] Speak Arabic. Words appear **while you are still speaking**, in the provisional line, and then move
      to the committed line. Nothing is re-transcribed from the beginning: earlier words do not reappear.
- [ ] Stop. Within about a second the final text is committed and inserted at the cursor.
- [ ] Speak English. The same, in English.
- [ ] Say Arabic, then English, in one recording. The language switches part-way through and the text from
      both is kept. This is the item most likely to expose a problem — note what the language label shows.
- [ ] Press `Escape` mid-recording. Nothing is inserted and the text is discarded.
- [ ] Unplug or mute the microphone mid-recording. The recording ends with an error rather than hanging.
- [ ] Hold the shortcut instead of pressing it, if push-to-talk is selected: it records while held and
      commits when released.
- [ ] With another application focused, the text is inserted **there**, at the cursor. It is not typed
      twice, and **Enter is never pressed** — the message is not submitted.

## 4. Text insertion and the clipboard

- [ ] Copy something to the clipboard, dictate with the insertion mode set to paste, and check afterwards
      that the clipboard still holds what you copied.
- [ ] Dictate into Notepad, then into a browser's address bar, then into VS Code's editor, then into a
      web page's text field. Each accepts the text.
- [ ] Dictate into an **elevated** application (a terminal run as administrator) from the non-elevated
      desktop app. Windows will not let it type; the application should show the text and offer to copy
      it, and say why. It must not silently drop the text, and it must not elevate itself.
- [ ] Click into a different window *while* a recording is being processed. The text must not land in the
      wrong window.

## 5. The floating overlay

- [ ] It appears near the cursor or the recording indicator's window, on the monitor you are working on.
- [ ] It shows the recording state, the elapsed time, a live waveform, the detected language, the
      provisional text and the final text.
- [ ] **It never takes keyboard focus.** Type in another window while it is up: your keystrokes go there,
      not to the overlay, and it does not disappear.
- [ ] It stays above other windows and does not appear in the taskbar or the alt-tab list.
- [ ] Move the window to a second monitor and record. The overlay appears on **that** monitor, at the
      right scale.
- [ ] Set the display scaling to 125%, 150% and 300% in turn. The overlay stays sharp and correctly sized
      at each one.
- [ ] Change the overlay position in Settings. It moves.
- [ ] With Arabic text on screen, check the direction: Arabic runs right to left, and an Arabic sentence
      containing an English word keeps both readable. This is bidirectional text and it is easy to get wrong.

## 6. The API server page

- [ ] The page shows the server's real state, the local and LAN URLs, the endpoint, the port and the bind
      address. Stop the server and watch it say so; start it and watch it come back.
- [ ] **Restart** while a client is mid-request. Other clients should not be cut off mid-stream.
- [ ] The firewall section shows the three profiles as they actually are. Compare it with
      `Get-NetFirewallProfile` in PowerShell — they should agree.
- [ ] The request count, active requests and recent errors match what you have sent.
- [ ] Send a request from another machine on the LAN using the LAN URL. It works, if the firewall allows it.
- [ ] With `server.api_key` set, a request without the key is refused and one with it succeeds.

## 7. Concurrent use

- [ ] Start the API server, send a transcription from `test-api.ps1` or a client, and **while it runs**
      start a dictation. Both should complete. The dictation must not restart the server, and the server
      must not stop the dictation.
- [ ] Change the network (unplug Ethernet, join Wi-Fi). The LAN URL in the interface updates to the new
      address.

## 8. Settings and persistence

- [ ] Change a setting, quit, and start again. It is still changed.
- [ ] Change the hotkey to one another application already owns. The application says the shortcut could
      not be registered and keeps working; it does not steal the other application's shortcut.
- [ ] Enable **Start with Windows**, then check `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
      The entry must name `TinyASR-Desktop.exe`, **not** `tinyasr-backend.exe`.
- [ ] Restart and confirm the application comes up with it, hidden in the tray if that is what is set.
- [ ] Switch between the dark and light themes. Every page is readable in both, and nothing is left
      unstyled.

## 9. Performance, by eye

- [ ] With the application idle and no recording running, Task Manager shows the backend near 0% CPU.
- [ ] The microphone is **not** open when dictation is idle — no recording indicator in the system tray,
      and no capture activity.
- [ ] Memory does not grow over ten recordings. Note the working set before and after in Task Manager.
- [ ] The first recording after a start is slower than the ones after it. That is the model loading, and
      it should be a few seconds, not a minute.

## 10. When something goes wrong

- [ ] Kill `tinyasr-backend.exe` while the interface is running. The interface notices and restarts it,
      and says so.
- [ ] After a crash, `%LOCALAPPDATA%\TinyASRDesktop\crash.log` (or `panic.log`) exists and names the
      faulting module, the address and what each thread was doing. Attach it to any bug report — it is
      what makes a crash diagnosable without a debugger.

---

## Recording the result

For every item, one of:

| mark | meaning |
|---|---|
| pass | done, and it behaved as described |
| fail | done, and it did not — write what happened instead |
| skipped | not attempted, and why |

An item that has not been attempted is **unverified**, not passed. The reports in this folder say which
items were verified automatically and which are still waiting for someone with a microphone.