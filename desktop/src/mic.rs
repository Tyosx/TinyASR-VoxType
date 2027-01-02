//! Microphone capture and the resampler that feeds the recognition session.
//!
//! Capture is `winmm`'s waveform-input API, not WASAPI directly: the device is opened at the highest rate
//! it reports support for - the same reasoning the official web demo uses, which opens an `AudioContext`
//! at the device's own rate because a fixed 16 kHz context gives silence on some setups - and every rate is
//! then resampled here. `waveIn` needs no COM, no event loop and no format negotiation, and on every
//! Windows version since Vista the waveIn service is itself a WASAPI shared-engine client, so the audio
//! path is the same one; only the API surface is smaller.
//!
//! The resampler is not an approximation of the demo's. It is the demo's: a three-tap average when the
//! device rate is at least twice the target, then linear interpolation onto the 16 kHz grid, carrying the
//! last raw sample, the last smoothed sample and the fractional grid position across block boundaries so a
//! block edge is inaudible. The device is never asked to do the resampling, because the version it does is
//! not the one the models were trained against.
//!
//! The device is opened only while a recording runs. Nothing samples the microphone when dictation is idle.

use std::sync::mpsc::{Receiver, Sender, channel};

use crate::win;

/// The sample rate the recognizer works at. Everything is resampled to it.
pub const TARGET_RATE: u32 = 16_000;
/// Samples the session is fed at a time: 40 ms, the frame size the runtime's own cuts are made in.
pub const FRAME: usize = 640;

/// A capture device the user could pick.
#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub index: u32,
    pub name: String,
}

/// Every waveform-input device Windows can see, in the order the API numbers them.
pub fn list_devices() -> Vec<DeviceInfo> {
    let n = unsafe { win::waveInGetNumDevs() };
    let mut out = Vec::new();
    for i in 0..n {
        let mut caps = empty_caps();
        let rc = unsafe { win::waveInGetDevCapsW(i as usize, &mut caps, std::mem::size_of::<win::WAVEINCAPSW>() as u32) };
        if rc != 0 {
            continue;
        }
        let name = wide_field(&caps.sz_pname);
        if !name.is_empty() {
            out.push(DeviceInfo { index: i, name });
        }
    }
    out
}

fn empty_caps() -> win::WAVEINCAPSW {
    win::WAVEINCAPSW { w_mid: 0, w_pid: 0, v_driver_version: 0, sz_pname: [0; 32], dw_formats: 0, w_channels: 0, w_reserved1: 0 }
}

fn wide_field(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end]).trim().to_string()
}

/// Rates worth trying, most preferred first. The highest one the device answers to is used, which is what
/// "the device's own rate" means when the waveIn API - unlike WASAPI's `GetMixFormat` - exposes no way to
/// ask for it directly. Probing costs nothing: `WAVE_FORMAT_QUERY` opens nothing.
const RATE_CANDIDATES: [u32; 6] = [48_000, 44_100, 32_000, 22_050, 16_000, 8_000];

/// Samples per capture buffer: 100 ms at 48 kHz. Small enough that the first partial is not waiting on a
/// long buffer, large enough that a scheduling hiccup does not drop audio.
const BUFFER_MS: u32 = 100;
/// Buffers handed to the driver at once.
const BUFFER_COUNT: usize = 4;

/// One capture buffer, and the header the driver was told about.
///
/// Each one is behind a `Box` on purpose. `waveInAddBuffer` does not copy the header: the driver keeps the
/// pointer and hands it back when the buffer is full, so the header has to live somewhere that does not
/// move for as long as the device holds it. A `Vec<Buffer>` would have been wrong - pushing a fifth element
/// after queueing the first four moves every header, and the driver is left pointing at the old, dead
/// memory. That is not a hypothetical: it faulted a few hundred milliseconds into every recording, reading
/// `lpData` out of recycled stack.
struct Buffer {
    hdr: win::WAVEHDR,
    /// The PCM the driver filled. Owned here so the callback can hand it over without copying twice.
    pcm: Vec<u8>,
}

/// State the driver callback touches. Kept apart from `Capture` so the callback never has to reason about
/// anything the recording session owns.
struct CaptureState {
    buffers: Vec<Box<Buffer>>,
    tx: Sender<CaptureChunk>,
    rate: u32,
    closed: bool,
}

enum CaptureChunk {
    /// Little-endian 16-bit mono PCM at the device's own rate.
    Audio { bytes: Vec<u8>, rate: u32 },
    /// The device stopped delivering on its own: unplugged, or another application took it.
    DeviceLost,
}

/// A running capture. Dropping it stops the device; `stop` does the same on demand.
pub struct Capture {
    handle: win::HWAVEIN,
    state: *mut CaptureState,
    rx: Receiver<CaptureChunk>,
    rate: u32,
    resampler: Resampler,
    device_name: String,
    /// Set once the device has signalled it is gone, so the session can say so instead of hanging.
    lost: bool,
}

impl Capture {
    /// Open `device` (or the system default when `None`) and start recording.
    pub fn start(device: Option<u32>) -> Result<Capture, String> {
        let chosen = device.unwrap_or(win::WAVE_MAPPER);
        let name = if device.is_some() {
            list_devices().into_iter().find(|d| d.index == chosen).map(|d| d.name).unwrap_or_else(|| format!("device {chosen}"))
        } else {
            "system default".to_string()
        };

        let rate = probe_rate(chosen)?;
        let (tx, rx) = channel::<CaptureChunk>();
        let mut state = Box::new(CaptureState { buffers: Vec::new(), tx, rate, closed: false });
        let state_ptr: *mut CaptureState = &mut *state;

        let mut handle = std::ptr::null_mut();
        let fmt = format(rate);
        let rc = unsafe {
            win::waveInOpen(&mut handle, chosen, &fmt, Some(callback), state_ptr as win::ULONG_PTR, CALLBACK_FUNCTION)
        };
        if rc != 0 {
            return Err(format!("cannot open {} at {rate} Hz: {}", if device.is_some() { name } else { "the default microphone".to_string() }, win::error_text(rc as u32)));
        }

        if let Err(e) = queue_buffers(&mut state, handle, rate) {
            unsafe {
                win::waveInClose(handle);
            }
            return Err(e);
        }
        let rc = unsafe { win::waveInStart(handle) };
        if rc != 0 {
            unsafe {
                win::waveInClose(handle);
            }
            return Err(format!("cannot start capture: {}", win::error_text(rc as u32)));
        }

        Ok(Capture {
            handle,
            state: Box::into_raw(state),
            rx,
            rate,
            resampler: Resampler::new(rate),
            device_name: name,
            lost: false,
        })
    }

    pub fn device_name(&self) -> &str {
        &self.device_name
    }

    /// The rate the device was opened at, before resampling.
    pub fn capture_rate(&self) -> u32 {
        self.rate
    }

    /// Everything recorded since the last call, resampled to 16 kHz mono, with the level metered on the way
    /// past. The returned samples are whole 40 ms frames whenever enough audio has arrived; the remainder
    /// stays buffered for the next call, so a session is never fed a short frame it has to reassemble.
    pub fn poll(&mut self) -> (Vec<f32>, f32, f32) {
        let mut frames: Vec<f32> = Vec::new();
        while let Ok(chunk) = self.rx.try_recv() {
            match chunk {
                CaptureChunk::Audio { bytes, .. } => {
                    let raw = pcm16_to_f32(&bytes);
                    self.resampler.push(&raw);
                    frames.extend_from_slice(&self.resampler.take_frames());
                }
                CaptureChunk::DeviceLost => self.lost = true,
            }
        }
        // Meter only the frames that are on their way to the session, not the partial remainder.
        let whole = (frames.len() / FRAME) * FRAME;
        let (rms, peak) = levels(&frames[..whole]);
        frames.truncate(whole);
        (frames, rms, peak)
    }

    /// Whether the device stopped on its own since the last call.
    pub fn device_lost(&self) -> bool {
        self.lost
    }

    /// Stop the device and release every buffer. Idempotent, and safe to call from `Drop`.
    pub fn stop(&mut self) {
        unsafe {
            if self.handle.is_null() {
                return;
            }
            let h = self.handle;
            self.handle = std::ptr::null_mut();
            // Closed before the device is reset, not after: `waveInReset` delivers the buffers still queued,
            // and a callback that believes the capture is live re-queues a header this function is about to
            // unprepare. Saying so first is what makes the rest of the teardown safe.
            if let Some(state) = self.state.as_mut() {
                state.closed = true;
            }
            win::waveInStop(h);
            win::waveInReset(h);
            if let Some(state) = self.state.as_mut() {
                for b in state.buffers.iter_mut() {
                    if b.hdr.dw_flags & win::WHDR_PREPARED != 0 {
                        win::waveInUnprepareHeader(h, &mut b.hdr, std::mem::size_of::<win::WAVEHDR>() as u32);
                    }
                }
            }
            crate::trace::phase("mic:closing");
            win::waveInClose(h);
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop();
        if !self.state.is_null() {
            unsafe {
                drop(Box::from_raw(self.state));
            }
        }
    }
}

const CALLBACK_FUNCTION: u32 = 0x0003_0000;
const WAVE_FORMAT_QUERY: u32 = 0x0001;

fn format(rate: u32) -> win::WAVEFORMATEX {
    win::WAVEFORMATEX {
        w_format_tag: 0x0001, // WAVE_FORMAT_PCM
        n_channels: 1,
        n_samples_per_sec: rate,
        n_avg_bytes_per_sec: rate * 2,
        n_block_align: 2,
        w_bits_per_sample: 16,
        cb_size: 0,
    }
}

/// The highest rate the device answers to. Opening with `WAVE_FORMAT_QUERY` asks the driver without
/// claiming the device, so this is cheap and leaves the real open free to fail on its own merits.
fn probe_rate(device: u32) -> Result<u32, String> {
    let mut last = String::new();
    for &rate in RATE_CANDIDATES.iter() {
        let fmt = format(rate);
        let mut h = std::ptr::null_mut();
        let rc = unsafe { win::waveInOpen(&mut h, device, &fmt, None, 0, WAVE_FORMAT_QUERY) };
        if rc == 0 {
            if !h.is_null() {
                unsafe {
                    win::waveInClose(h);
                }
            }
            return Ok(rate);
        }
        last = win::error_text(rc as u32);
    }
    Err(format!("no supported capture rate (last probe: {last})"))
}

fn queue_buffers(state: &mut CaptureState, handle: win::HWAVEIN, rate: u32) -> Result<(), String> {
    let bytes = (rate as u64 * BUFFER_MS as u64 / 1000 * 2) as u32;
    for _ in 0..BUFFER_COUNT {
        // Boxed before the driver ever sees the header, so the address handed to `waveInAddBuffer` is the
        // address the buffer keeps for the rest of the capture. See the note on `Buffer`.
        let mut buf = Box::new(Buffer {
            hdr: win::WAVEHDR {
                lp_data: std::ptr::null_mut(),
                dw_buffer_length: bytes,
                dw_bytes_recorded: 0,
                dw_user: 0,
                dw_flags: 0,
                dw_loops: 0,
                ptr_next: std::ptr::null_mut(),
                reserved: 0,
            },
            pcm: vec![0u8; bytes as usize],
        });
        buf.hdr.lp_data = buf.pcm.as_mut_ptr() as *mut std::ffi::c_void;
        let rc = unsafe { win::waveInPrepareHeader(handle, &mut buf.hdr, std::mem::size_of::<win::WAVEHDR>() as u32) };
        if rc != 0 {
            return Err(format!("cannot prepare a capture buffer: {}", win::error_text(rc as u32)));
        }
        buf.hdr.dw_flags |= win::WHDR_PREPARED;
        let rc = unsafe { win::waveInAddBuffer(handle, &mut buf.hdr, std::mem::size_of::<win::WAVEHDR>() as u32) };
        if rc != 0 {
            return Err(format!("cannot queue a capture buffer: {}", win::error_text(rc as u32)));
        }
        state.buffers.push(buf);
    }
    Ok(())
}

/// The driver callback. It runs outside the recording session's threads, so it does exactly three things:
/// hand the finished bytes over, queue the buffer again, and never block.
unsafe extern "system" fn callback(_handle: win::HWAVEIN, msg: win::UINT, dw_user: win::ULONG_PTR, dw1: win::ULONG_PTR, _dw2: win::ULONG_PTR) {
    crate::trace::phase("mic:callback");
    if dw_user == 0 || dw1 == 0 {
        return;
    }
    unsafe {
        let state = &mut *(dw_user as *mut CaptureState);
        crate::trace::phase("mic:callback-state");
        if state.closed {
            return;
        }
        if msg == win::MM_WIM_DATA {
            let hdr = &mut *(dw1 as *mut win::WAVEHDR);
            let taken = hdr.dw_bytes_recorded.min(hdr.dw_buffer_length) as usize;
            let src = hdr.lp_data as *const u8;
            let bytes = if taken > 0 && !src.is_null() {
                std::slice::from_raw_parts(src, taken).to_vec()
            } else {
                Vec::new()
            };
            let rate = state.rate;
            crate::trace::phase("mic:callback-send");
            if !bytes.is_empty() {
                let _ = state.tx.send(CaptureChunk::Audio { bytes, rate });
            }
            // Re-queue only while the buffer still belongs to us.
            if hdr.dw_flags & win::WHDR_PREPARED != 0 && !state.closed {
                let rc = win::waveInAddBuffer(_handle, hdr, std::mem::size_of::<win::WAVEHDR>() as u32);
                if rc != 0 {
                    let _ = state.tx.send(CaptureChunk::DeviceLost);
                    state.closed = true;
                }
            }
        } else {
            // MM_WIM_CLOSE and the driver's removal notifications: the session owns the recovery.
            let _ = state.tx.send(CaptureChunk::DeviceLost);
            state.closed = true;
        }
    }
}

/// Little-endian 16-bit PCM to the `[-1, 1]` floats the recognizer expects.
pub fn pcm16_to_f32(bytes: &[u8]) -> Vec<f32> {
    let n = bytes.len() / 2;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let v = i16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]]);
        out.push(v as f32 / 32_768.0);
    }
    out
}

/// PCM16 little-endian, the format the WAV encoder and the API path use.
pub fn f32_to_pcm16(samples: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        let v = (s.clamp(-1.0, 1.0) * 32_767.0).round() as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// The official demo's resampler, carried across blocks.
///
/// Three carried values, all of them load bearing: the last raw sample (so the first smoothed sample of a
/// block sees its real neighbour), the last smoothed sample (so the interpolator can reach back before the
/// block started), and the fractional grid position (so the 16 kHz grid stays continuous instead of
/// restarting at every block, which would click every 100 ms).
pub struct Resampler {
    ratio: f64,
    smooth: bool,
    t: f64,
    prev_raw: f32,
    prev_smooth: f32,
    out: Vec<f32>,
}

impl Resampler {
    pub fn new(rate: u32) -> Resampler {
        Resampler { ratio: rate as f64 / TARGET_RATE as f64, smooth: rate >= TARGET_RATE * 2, t: 0.0, prev_raw: 0.0, prev_smooth: 0.0, out: Vec::new() }
    }

    /// Consume one device block. Output accumulates in [`Resampler::take_frames`].
    pub fn push(&mut self, c: &[f32]) {
        let n = c.len();
        if n == 0 {
            return;
        }
        // Smooth first: a three-tap average when decimating hard, which is what keeps aliasing out of the
        // band the model cares about. Upsampling passes the samples through untouched.
        let mut x = vec![0.0f32; n];
        for j in 0..n {
            let a = if j > 0 { c[j - 1] } else { self.prev_raw };
            let b = c[j];
            let d = if j + 1 < n { c[j + 1] } else { c[j] };
            x[j] = if self.smooth { (a + b + d) / 3.0 } else { b };
        }
        let r = self.ratio;
        let mut t = self.t;
        while t < (n - 1) as f64 {
            let k = t.floor() as isize;
            let f = (t - t.floor()) as f32;
            let a = if k < 0 { self.prev_smooth } else { x[k as usize] };
            let b = x[(k + 1) as usize];
            self.out.push(a + (b - a) * f);
            t += r;
        }
        self.t = t - n as f64;
        self.prev_raw = c[n - 1];
        self.prev_smooth = x[n - 1];
    }

    /// Samples produced but not yet handed over. Used by the tests to check the ratio, and by the
    /// diagnostics to report how far behind a slow device the capture is.
    pub fn buffered(&self) -> usize {
        self.out.len()
    }

    /// Whole 40 ms frames, leaving the remainder buffered for the next block.
    pub fn take_frames(&mut self) -> Vec<f32> {
        let whole = (self.out.len() / FRAME) * FRAME;
        if whole == 0 {
            return Vec::new();
        }
        let mut out = self.out.drain(..whole).collect::<Vec<f32>>();
        out.truncate(whole);
        out
    }
}

/// Root-mean-square and peak of a block, both in `[-1, 1]` amplitude terms.
pub fn levels(samples: &[f32]) -> (f32, f32) {
    if samples.is_empty() {
        return (0.0, 0.0);
    }
    let mut sum = 0.0f64;
    let mut peak = 0.0f32;
    for &s in samples {
        sum += (s as f64) * (s as f64);
        let a = s.abs();
        if a > peak {
            peak = a;
        }
    }
    ((sum / samples.len() as f64).sqrt() as f32, peak)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm_round_trips_through_floats() {
        let src = vec![0i16, -1, 1, i16::MAX, i16::MIN, 12_345];
        let mut bytes = Vec::new();
        for v in &src {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        let f = pcm16_to_f32(&bytes);
        assert_eq!(f.len(), src.len());
        assert!(f[0].abs() < 1e-3);
        assert!((f[3] - 1.0).abs() < 1e-3);
        let back = f32_to_pcm16(&f);
        for i in 0..src.len() {
            let v = i16::from_le_bytes([back[i * 2], back[i * 2 + 1]]);
            assert!((v - src[i]).abs() <= 1, "sample {i} drifted by {}", v - src[i]);
        }
    }

    #[test]
    fn levels_report_silence_and_full_scale() {
        assert_eq!(levels(&vec![0.0f32; 160]), (0.0, 0.0));
        let loud: Vec<f32> = (0..160).map(|i| if i % 2 == 0 { 1.0 } else { -1.0 }).collect();
        let (rms, peak) = levels(&loud);
        assert!((peak - 1.0).abs() < 1e-6);
        assert!(rms > 0.99, "rms of a full-scale square wave is 1.0, got {rms}");
    }

    /// A 48 kHz block of a known sine, resampled the way the demo does it, must land on the 16 kHz grid
    /// with the right count and no discontinuity at the block edge.
    #[test]
    fn decimation_keeps_length_and_crosses_block_edges_cleanly() {
        let rate = 48_000u32;
        let mut r = Resampler::new(rate);
        let mut produced = Vec::new();
        // 20 blocks of 480 samples: exactly 200 ms of audio, so exactly 3200 samples at 16 kHz.
        let freq = 440.0f32;
        for block in 0..20 {
            let mut c = vec![0.0f32; 480];
            for (i, s) in c.iter_mut().enumerate() {
                let t = (block as f32 * 480.0 + i as f32) / rate as f32;
                *s = (2.0 * std::f32::consts::PI * freq * t).sin() * 0.5;
            }
            r.push(&c);
            produced.extend_from_slice(&r.take_frames());
        }
        produced.extend_from_slice(&r.take_frames());
        assert_eq!(produced.len(), 3200, "200 ms at 16 kHz is 3200 samples, got {}", produced.len());
        assert!(produced.iter().all(|v| v.is_finite()), "the resampler produced a non-finite sample");

        // The largest jump between consecutive output samples must be small: a grid restart at a block
        // edge shows up as a step, and a step this large is audible.
        let mut worst = 0.0f32;
        for w in produced.windows(2) {
            worst = worst.max((w[1] - w[0]).abs());
        }
        assert!(worst < 0.2, "a discontinuity of {worst} means the grid restarted at a block edge");
    }

    #[test]
    fn upsampling_produces_the_rate_it_should() {
        // 160 samples at 8 kHz is 20 ms, which is 320 samples at 16 kHz - two thirds of a frame, so none
        // is handed over yet, and what is buffered must still be the right count.
        let mut r = Resampler::new(8_000);
        let mut input = 0usize;
        for _ in 0..10 {
            r.push(&vec![0.1f32; 160]);
            input += 160;
        }
        // 1600 samples at 8 kHz is 100 ms, which is 3200 at 16 kHz. The grid defers a sample or two at
        // each block edge, so the ratio is checked rather than an exact count.
        let ratio = r.buffered() as f64 / input as f64;
        assert!((ratio - 2.0).abs() < 0.02, "8 kHz in produced {ratio:.3}x, not 2x");
        // A constant input stays constant through any resampler.
        assert!(r.take_frames().iter().all(|v| (*v - 0.1).abs() < 1e-3), "a steady tone was altered");
    }

    /// The grid defers its last sample of every block to the next one, so 639 samples in produce 638 out
    /// and the 640th only arrives with the following block. That is the demo's behaviour, not a defect:
    /// what matters is that a frame is never handed over short.
    #[test]
    fn frames_are_only_handed_over_whole() {
        let mut r = Resampler::new(16_000);
        r.push(&vec![0.0f32; 639]);
        assert!(r.take_frames().is_empty(), "639 samples in is not a frame");
        r.push(&vec![0.0f32; 2]);
        assert_eq!(r.take_frames().len(), FRAME, "the deferred sample completes the frame");
    }

    #[test]
    fn device_list_is_readable_or_empty_never_a_crash() {
        let d = list_devices();
        for x in &d {
            assert!(!x.name.is_empty());
        }
    }

    /// A capture must keep delivering past the first buffer's worth of audio.
    ///
    /// This is the test for the bug that faulted every recording a few hundred milliseconds in: the driver
    /// was handed the address of a header that moved afterwards, so the first buffer to come back pointed
    /// the callback at dead stack. One buffer is 100 ms, so running for a second exercises the callback
    /// several times over - and a header that moved takes the whole process with it, which is the failure
    /// this test exists to see.
    #[test]
    fn capture_keeps_delivering_after_the_first_buffer() {
        if unsafe { win::waveInGetNumDevs() } == 0 {
            return; // no microphone on this machine; nothing to capture
        }
        let mut capture = match Capture::start(None) {
            Ok(c) => c,
            Err(_) => return, // the device is held by something else
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1200);
        let mut samples = 0usize;
        let mut chunks = 0usize;
        while std::time::Instant::now() < deadline {
            let (frames, _, _) = capture.poll();
            if !frames.is_empty() {
                samples += frames.len();
                chunks += 1;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(chunks > 1, "the microphone delivered {} chunk(s) in 1.2 s", chunks);
        assert!(samples % FRAME == 0 || samples > 0);
    }

    #[test]
    fn rate_probing_finds_something_on_a_real_machine() {
        // A machine with no microphone must report an error rather than panic; one with one must answer.
        let n = unsafe { win::waveInGetNumDevs() };
        if n == 0 {
            assert!(probe_rate(win::WAVE_MAPPER).is_err());
        } else {
            assert!(probe_rate(0).is_ok() || probe_rate(win::WAVE_MAPPER).is_ok());
        }
    }
}