//! Live 5-band level meter driven by a Core Audio process tap (system output mix).
//! Only band magnitudes are computed; audio is never stored or written anywhere.

use crate::events::{self, Sink};
use crate::util;
use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::AnyObject;
use objc2::AllocAnyThread;
use objc2_core_audio::*;
use objc2_core_audio_types::{AudioBufferList, AudioTimeStamp};
use objc2_core_foundation::CFDictionary;
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};
use std::ffi::{c_void, CStr};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const BANDS: usize = 5;
const N: usize = 1024;

enum Running {
    Tap(Capture),
    Fake(Arc<AtomicBool>),
}

// The capture's handles are only touched under this lock, from Swift's main thread.
unsafe impl Send for Running {}

static STATE: Mutex<Option<Running>> = Mutex::new(None);

/// Starts capturing (idempotent). False when the tap couldn't be set up (e.g. no audio-capture permission).
pub fn start(sink: Sink) -> bool {
    let mut state = util::lock(&STATE);
    if state.is_some() {
        return true;
    }
    if let Ok(interval) = std::env::var("ENCORE_DEBUG_FAKEAUDIO") {
        // Debug: drive the bars with random levels to measure rendering cost without the capture prompt.
        let interval = Duration::from_secs_f64(interval.parse::<f64>().ok().filter(|v| *v > 0.0).unwrap_or(0.1));
        let running = Arc::new(AtomicBool::new(true));
        let flag = running.clone();
        util::spawn("fake-levels", move || {
            let mut seed = util::now().to_bits() | 1;
            while flag.load(Ordering::Relaxed) {
                let bands: [f32; BANDS] = std::array::from_fn(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    0.1 + 0.9 * (seed % 10_000) as f32 / 10_000.0
                });
                emit(&sink, &bands);
                std::thread::sleep(interval);
            }
        });
        *state = Some(Running::Fake(running));
        return true;
    }
    let mut capture = Capture::default();
    if capture.set_up(sink) {
        *state = Some(Running::Tap(capture));
        true
    } else {
        capture.tear_down();
        false
    }
}

pub fn stop() {
    match util::lock(&STATE).take() {
        Some(Running::Tap(mut c)) => c.tear_down(),
        Some(Running::Fake(flag)) => flag.store(false, Ordering::Relaxed),
        None => {}
    }
}

fn emit(sink: &Sink, bands: &[f32; BANDS]) {
    let bytes: Vec<u8> = bands.iter().flat_map(|b| b.to_le_bytes()).collect();
    sink.emit(events::LEVELS, &serde_json::Map::new(), &bytes);
}

#[derive(Default)]
struct Capture {
    tap: AudioObjectID,
    aggregate: AudioObjectID,
    io_proc: AudioDeviceIOProcID,
    block: Option<RcBlock<dyn Fn(NonNull<AudioTimeStamp>, NonNull<AudioBufferList>, NonNull<AudioTimeStamp>, NonNull<AudioBufferList>, NonNull<AudioTimeStamp>)>>,
    queue: Option<DispatchRetained<DispatchQueue>>,
    live: Option<Arc<AtomicBool>>,
}

fn key(k: &CStr) -> Retained<NSString> {
    NSString::from_str(k.to_str().unwrap_or_default())
}

fn any<T: objc2::Message>(o: &T) -> &AnyObject {
    // Every Objective-C object is an AnyObject.
    unsafe { &*(o as *const T as *const AnyObject) }
}

fn dictionary(pairs: &[(Retained<NSString>, &AnyObject)]) -> Retained<NSDictionary<NSString, AnyObject>> {
    let keys: Vec<&NSString> = pairs.iter().map(|(k, _)| &**k).collect();
    let values: Vec<&AnyObject> = pairs.iter().map(|(_, v)| *v).collect();
    NSDictionary::from_slices(&keys, &values)
}

fn address(selector: AudioObjectPropertySelector) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    }
}

/// Reads a CFString property (returned +1) as an owned string.
unsafe fn string_property(object: AudioObjectID, selector: AudioObjectPropertySelector) -> Option<Retained<NSString>> {
    let addr = address(selector);
    let mut value: *mut c_void = std::ptr::null_mut();
    let mut size = std::mem::size_of::<*mut c_void>() as u32;
    let status = AudioObjectGetPropertyData(
        object,
        NonNull::from(&addr),
        0,
        std::ptr::null(),
        NonNull::from(&mut size),
        NonNull::from(&mut value).cast(),
    );
    if status != 0 || value.is_null() {
        return None;
    }
    Retained::from_raw(value.cast::<NSString>())
}

impl Capture {
    fn set_up(&mut self, sink: Sink) -> bool {
        autoreleasepool(|_| unsafe { self.set_up_inner(sink) })
    }

    unsafe fn set_up_inner(&mut self, sink: Sink) -> bool {
        let exclude: Retained<NSArray<NSNumber>> = NSArray::new();
        let desc = CATapDescription::initStereoGlobalTapButExcludeProcesses(CATapDescription::alloc(), &exclude);
        desc.setName(&NSString::from_str("Encore level tap"));
        desc.setPrivate(true);
        desc.setMuteBehavior(CATapMuteBehavior::Unmuted);
        let mut tap: AudioObjectID = 0;
        if AudioHardwareCreateProcessTap(Some(&desc), &mut tap) != 0 {
            return false;
        }
        self.tap = tap;
        let Some(tap_uid) = string_property(tap, kAudioTapPropertyUID) else { return false };

        let device_uid = NSString::from_str(&format!("encore.levels.{}", objc2_foundation::NSUUID::new().UUIDString()));
        let name = NSString::from_str("Encore Levels");
        let yes = NSNumber::new_bool(true);
        let sub_tap = dictionary(&[(key(kAudioSubTapUIDKey), any(&*tap_uid)), (key(kAudioSubTapDriftCompensationKey), any(&*yes))]);
        let taps = NSArray::from_slice(&[&*sub_tap]);
        let output = default_output_uid();
        let sub_device = output.as_ref().map(|out| dictionary(&[(key(kAudioSubDeviceUIDKey), any(&**out))]));
        let sub_devices = sub_device.as_ref().map(|d| NSArray::from_slice(&[&**d]));
        let mut pairs = vec![
            (key(kAudioAggregateDeviceNameKey), any(&*name)),
            (key(kAudioAggregateDeviceUIDKey), any(&*device_uid)),
            (key(kAudioAggregateDeviceIsPrivateKey), any(&*yes)),
            (key(kAudioAggregateDeviceTapAutoStartKey), any(&*yes)),
            (key(kAudioAggregateDeviceTapListKey), any(&*taps)),
        ];
        if let (Some(out), Some(list)) = (&output, &sub_devices) {
            pairs.push((key(kAudioAggregateDeviceMainSubDeviceKey), any(&**out)));
            pairs.push((key(kAudioAggregateDeviceSubDeviceListKey), any(&**list)));
        }
        let description = dictionary(&pairs);
        let mut aggregate: AudioObjectID = 0;
        // NSDictionary is toll-free bridged with CFDictionary.
        let cf = &*(Retained::as_ptr(&description) as *const CFDictionary);
        if AudioHardwareCreateAggregateDevice(cf, NonNull::from(&mut aggregate)) != 0 {
            return false;
        }
        self.aggregate = aggregate;

        let live = Arc::new(AtomicBool::new(true));
        self.live = Some(live.clone());
        let analyzer = Mutex::new(BandAnalyzer::new(nominal_rate(aggregate)));
        let block = RcBlock::new(
            move |_now: NonNull<AudioTimeStamp>,
                  input: NonNull<AudioBufferList>,
                  _input_time: NonNull<AudioTimeStamp>,
                  _output: NonNull<AudioBufferList>,
                  _output_time: NonNull<AudioTimeStamp>| {
                if !live.load(Ordering::Relaxed) {
                    return;
                }
                if let Some(bands) = util::lock(&analyzer).process(input.as_ptr()) {
                    if live.load(Ordering::Relaxed) {
                        emit(&sink, &bands);
                    }
                }
            },
        );
        let queue = DispatchQueue::new("encore.audiolevels", None);
        let mut io_proc: AudioDeviceIOProcID = None;
        let status = AudioDeviceCreateIOProcIDWithBlock(
            NonNull::from(&mut io_proc),
            aggregate,
            Some(&queue),
            RcBlock::as_ptr(&block) as AudioDeviceIOBlock,
        );
        self.block = Some(block);
        self.queue = Some(queue);
        if status != 0 || io_proc.is_none() {
            return false;
        }
        self.io_proc = io_proc;
        AudioDeviceStart(aggregate, io_proc) == 0
    }

    fn tear_down(&mut self) {
        if let Some(live) = &self.live {
            live.store(false, Ordering::Relaxed);
        }
        unsafe {
            if self.aggregate != 0 {
                if self.io_proc.is_some() {
                    AudioDeviceStop(self.aggregate, self.io_proc);
                    AudioDeviceDestroyIOProcID(self.aggregate, self.io_proc);
                }
                AudioHardwareDestroyAggregateDevice(self.aggregate);
            }
            if self.tap != 0 {
                AudioHardwareDestroyProcessTap(self.tap);
            }
        }
        *self = Capture::default();
    }
}

fn default_output_uid() -> Option<Retained<NSString>> {
    unsafe {
        let addr = address(kAudioHardwarePropertyDefaultSystemOutputDevice);
        let mut device: AudioObjectID = 0;
        let mut size = std::mem::size_of::<AudioObjectID>() as u32;
        let status = AudioObjectGetPropertyData(
            kAudioObjectSystemObject as AudioObjectID,
            NonNull::from(&addr),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(&mut device).cast(),
        );
        if status != 0 || device == 0 {
            return None;
        }
        string_property(device, kAudioDevicePropertyDeviceUID)
    }
}

fn nominal_rate(device: AudioObjectID) -> f64 {
    unsafe {
        let addr = address(kAudioDevicePropertyNominalSampleRate);
        let mut rate: f64 = 0.0;
        let mut size = std::mem::size_of::<f64>() as u32;
        let status = AudioObjectGetPropertyData(
            device,
            NonNull::from(&addr),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(&mut rate).cast(),
        );
        if status == 0 && rate > 8000.0 { rate } else { 48000.0 }
    }
}

/// Mono mixdown -> 1024-point Hann FFT -> 5 log-spaced bands (60 Hz-12 kHz) -> dB mapped to 0...1, at most 10 times a second.
pub struct BandAnalyzer {
    ring: Vec<f32>,
    head: usize,
    window: Vec<f32>,
    fft: Fft,
    smoothed: [f32; BANDS],
    /// Per-band auto-gain: the recent loudest level, jumping up at once and easing down ~1 dB/s, so loud masters
    /// don't pin every bar at the top and quiet songs still move.
    ceiling: [f32; BANDS],
    last_publish: Option<Instant>,
    ranges: [(usize, usize); BANDS],
}

/// 10 updates a second: each one redraws the glass card.
const MIN_INTERVAL: Duration = Duration::from_millis(100);
/// Music spectra fall ~with frequency; tilt so the upper bands move too.
const TILT: [f32; BANDS] = [0.0, 3.0, 7.0, 11.0, 15.0];

impl BandAnalyzer {
    pub fn new(sample_rate: f64) -> Self {
        let bin_width = sample_rate / N as f64;
        let ratio = (12000.0f64 / 60.0).powf(1.0 / BANDS as f64);
        let ranges = std::array::from_fn(|i| {
            let lo = ((60.0 * ratio.powi(i as i32) / bin_width).round() as usize).max(1);
            let hi = ((60.0 * ratio.powi(i as i32 + 1) / bin_width).round() as usize).max(lo + 1).min(N / 2 - 1);
            (lo, hi)
        });
        // Denormalized Hann, as vDSP's hanningDenormalized full window.
        let window = (0..N).map(|i| 0.5 * (1.0 - (2.0 * std::f32::consts::PI * i as f32 / N as f32).cos())).collect();
        BandAnalyzer {
            ring: vec![0.0; N],
            head: 0,
            window,
            fft: Fft::new(N),
            smoothed: [0.0; BANDS],
            ceiling: [-30.0; BANDS],
            last_publish: None,
            ranges,
        }
    }

    fn push(&mut self, s: f32) {
        self.ring[self.head] = s;
        self.head = (self.head + 1) % N;
    }

    /// Feeds one IO cycle (interleaved or planar float buffers); returns new band levels when it's time to publish.
    pub fn process(&mut self, list: *const AudioBufferList) -> Option<[f32; BANDS]> {
        let buffers = unsafe {
            let count = (*list).mNumberBuffers as usize;
            if count == 0 {
                return None;
            }
            std::slice::from_raw_parts((*list).mBuffers.as_ptr(), count)
        };
        let floats = |b: &objc2_core_audio_types::AudioBuffer| -> &[f32] {
            if b.mData.is_null() {
                return &[];
            }
            unsafe { std::slice::from_raw_parts(b.mData as *const f32, b.mDataByteSize as usize / 4) }
        };
        if buffers.len() > 1 {
            let frames = floats(&buffers[0]).len();
            for i in 0..frames {
                let (mut sum, mut count) = (0.0, 0.0);
                for b in buffers {
                    if let Some(v) = floats(b).get(i) {
                        sum += v;
                        count += 1.0;
                    }
                }
                self.push(if count > 0.0 { sum / count } else { 0.0 });
            }
        } else {
            let data = floats(&buffers[0]);
            let channels = (buffers[0].mNumberChannels as usize).max(1);
            for frame in data.chunks_exact(channels) {
                self.push(frame.iter().sum::<f32>() / channels as f32);
            }
        }

        let now = Instant::now();
        if self.last_publish.is_some_and(|t| now.duration_since(t) < MIN_INTERVAL) {
            return None;
        }
        self.last_publish = Some(now);
        Some(self.analyze())
    }

    fn analyze(&mut self) -> [f32; BANDS] {
        let mut re: Vec<f32> = (0..N).map(|i| self.ring[(self.head + i) % N] * self.window[i]).collect();
        let mut im = vec![0.0f32; N];
        self.fft.forward(&mut re, &mut im);
        // Same scale as vDSP's packed real FFT (2x the DFT) normalised by 1/n^2: a full-scale sine is ~0 dB.
        let norm = 1.0 / (N * N) as f32;
        for (i, &(lo, hi)) in self.ranges.iter().enumerate() {
            let peak = (lo..=hi).map(|k| 4.0 * (re[k] * re[k] + im[k] * im[k])).fold(0.0f32, f32::max);
            let db = 10.0 * (peak * norm + 1e-12).log10() + TILT[i];
            self.ceiling[i] = db.max((self.ceiling[i] - 0.05).max(-45.0));
            let range = 22.0; // dB shown below the ceiling
            let linear = ((db - (self.ceiling[i] - range)) / range).clamp(0.0, 1.0);
            let target = linear.powf(1.25); // slight expansion, so peaks stand out
            let delta = target - self.smoothed[i];
            self.smoothed[i] += delta * if delta > 0.0 { 0.7 } else { 0.18 };
        }
        self.smoothed
    }
}

/// In-place iterative radix-2 complex FFT with precomputed twiddles.
struct Fft {
    cos: Vec<f32>,
    sin: Vec<f32>,
    rev: Vec<usize>,
}

impl Fft {
    fn new(n: usize) -> Self {
        let bits = n.trailing_zeros();
        let rev = (0..n).map(|i| i.reverse_bits() >> (usize::BITS - bits)).collect();
        let angle = |k: usize| -2.0 * std::f64::consts::PI * k as f64 / n as f64;
        Fft {
            cos: (0..n / 2).map(|k| angle(k).cos() as f32).collect(),
            sin: (0..n / 2).map(|k| angle(k).sin() as f32).collect(),
            rev,
        }
    }

    fn forward(&self, re: &mut [f32], im: &mut [f32]) {
        let n = re.len();
        for i in 0..n {
            let j = self.rev[i];
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut size = 2;
        while size <= n {
            let half = size / 2;
            let step = n / size;
            for start in (0..n).step_by(size) {
                for k in 0..half {
                    let (c, s) = (self.cos[k * step], self.sin[k * step]);
                    let (a, b) = (start + k, start + k + half);
                    let tr = re[b] * c - im[b] * s;
                    let ti = re[b] * s + im[b] * c;
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
            }
            size *= 2;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_matches_dft() {
        let n = 16;
        let fft = Fft::new(n);
        let signal: Vec<f32> = (0..n).map(|i| (i as f32 * 0.7).sin() + 0.3 * (i as f32 * 2.1).cos()).collect();
        let (mut re, mut im) = (signal.clone(), vec![0.0; n]);
        fft.forward(&mut re, &mut im);
        for k in 0..n {
            let (mut r, mut m) = (0.0f64, 0.0f64);
            for (t, x) in signal.iter().enumerate() {
                let a = -2.0 * std::f64::consts::PI * (k * t) as f64 / n as f64;
                r += *x as f64 * a.cos();
                m += *x as f64 * a.sin();
            }
            assert!((re[k] as f64 - r).abs() < 1e-3 && (im[k] as f64 - m).abs() < 1e-3, "bin {k}");
        }
    }

    #[test]
    fn loud_tone_lights_its_band() {
        let mut a = BandAnalyzer::new(48000.0);
        // 100 Hz full-scale sine, stereo interleaved, ~0.1 s per call.
        let mut samples = Vec::new();
        for i in 0..4800 {
            let s = (2.0 * std::f32::consts::PI * 100.0 * i as f32 / 48000.0).sin();
            samples.extend([s, s]);
        }
        let buffer = objc2_core_audio_types::AudioBuffer {
            mNumberChannels: 2,
            mDataByteSize: (samples.len() * 4) as u32,
            mData: samples.as_mut_ptr().cast(),
        };
        let list = AudioBufferList { mNumberBuffers: 1, mBuffers: [buffer] };
        let bands = a.process(&list).unwrap();
        assert!(bands[0] > 0.5, "{bands:?}");
        assert!(bands[4] < bands[0], "{bands:?}");
        assert!(a.process(&list).is_none(), "rate limited");
    }
}
