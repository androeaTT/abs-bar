//! Audio visualizer: records what the default output plays and lets libcava turn it into bars.

use std::cell::{Cell, RefCell};
use std::ffi::{c_double, c_int, c_uint, c_void};
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use libpulse_binding as pulse;
use pulse::context::subscribe::InterestMaskSet;
use pulse::def::BufferAttr;
use pulse::sample::{Format, Spec};
use pulse::stream::{FlagSet, PeekResult, State as StreamState, Stream};
use pulse::time::MicroSeconds;

use super::pulse_session::{Session, message};
use crate::state::State;

/// Bars on screen, half of them per channel.
pub const BARS: usize = 14;

const RATE: u32 = 44_100;
const CHANNELS: usize = 2;
/// Audio per step. 10 ms means 100 steps a second.
const STEP_FRAMES: usize = RATE as usize / 100;
/// With no audio for this long the bars are fed silence, so that they fall instead of freezing.
const STARVED: Duration = Duration::from_millis(30);
/// The visualizer hides after this much silence.
const HIDE_AFTER: Duration = Duration::from_secs(3);
/// Bars below this are invisible.
const EPSILON: f64 = 0.00001;

/// The part of libcava that does the maths. Its other API exposes large unstable structs.
mod ffi {
    use super::*;
    unsafe extern "C" {
        pub fn cava_init(
            bars: c_int,
            rate: c_uint,
            channels: c_int,
            autosens: c_int,
            noise_reduction: c_double,
            low_cut_off: c_int,
            high_cut_off: c_int,
        ) -> *mut c_void;
        pub fn cava_execute(
            input: *mut c_double,
            samples: c_int,
            output: *mut c_double,
            plan: *mut c_void,
        );
        pub fn cava_destroy(plan: *mut c_void);
    }
}

/// libcava plans its transforms with FFTW, whose planner is not thread safe.
static PLANNER: Mutex<()> = Mutex::new(());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub type Bars = [f64; BARS];

/// libcava set up for stereo input.
pub struct Analyzer {
    plan: NonNull<c_void>,
}

impl Analyzer {
    pub fn new() -> Self {
        let _planner = lock(&PLANNER);
        // SAFETY: plain values, all within the ranges cavacore.h documents.
        let plan = unsafe {
            ffi::cava_init((BARS / 2) as c_int, RATE, CHANNELS as c_int, 1, 0.77, 50, 10_000)
        };
        Self { plan: NonNull::new(plan).expect("libcava is out of memory") }
    }

    /// Feeds interleaved samples in the 16-bit range, returns the bars from left to right:
    /// low frequencies in the middle, 0 to 1.
    pub fn execute(&mut self, samples: &mut [f64]) -> Bars {
        let mut raw = [0.0; BARS];
        // libcava discards what does not fit its buffer; feed long input in pieces instead.
        for chunk in samples.chunks_mut(STEP_FRAMES * CHANNELS) {
            // SAFETY: the plan is valid until drop; `raw` holds bars * channels values.
            unsafe {
                ffi::cava_execute(
                    chunk.as_mut_ptr(),
                    chunk.len() as c_int,
                    raw.as_mut_ptr(),
                    self.plan.as_ptr(),
                );
            }
        }
        // libcava gives left then right, each from low to high.
        raw[..BARS / 2].reverse();
        raw.map(|v| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 })
    }
}

impl Default for Analyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Analyzer {
    fn drop(&mut self) {
        let _planner = lock(&PLANNER);
        // SAFETY: created by cava_init, not used afterwards.
        unsafe { ffi::cava_destroy(self.plan.as_ptr()) }
    }
}

/// Decides when the visualizer is hidden: at once visible with sound, hidden after a pause.
#[derive(Debug)]
struct Gate {
    silent: bool,
    quiet_since: Option<Instant>,
}

impl Gate {
    /// Returns the new state if it changed.
    fn update(&mut self, bars: &Bars, now: Instant) -> Option<bool> {
        let silent = if bars.iter().any(|&bar| bar > EPSILON) {
            self.quiet_since = None;
            false
        } else {
            let since = *self.quiet_since.get_or_insert(now);
            self.silent || now - since >= HIDE_AFTER
        };
        (silent != self.silent).then(|| {
            self.silent = silent;
            silent
        })
    }
}

/// Live visualizer data.
#[derive(Clone)]
pub struct Cava {
    /// Nothing is playing. While true, the bars do not change.
    pub silent: State<bool>,
    bars: Arc<Mutex<Bars>>,
}

impl Cava {
    /// A visualizer that shows fixed bars.
    pub fn fixed(bars: Option<Bars>) -> Self {
        Self {
            silent: State::new(bars.is_none()),
            bars: Arc::new(Mutex::new(bars.unwrap_or_default())),
        }
    }

    /// Starts recording in a thread of its own. Reconnects when the audio server restarts.
    pub fn start() -> Self {
        let this = Self::fixed(None);
        let (sender, receiver) = async_channel::unbounded();
        let bars = this.bars.clone();
        thread::Builder::new()
            .name("cava".into())
            .spawn(move || {
                while !sender.is_closed() {
                    let result = record(&bars, &sender);
                    *lock(&bars) = [0.0; BARS];
                    let _ = sender.send_blocking(true);
                    // A changed output is no failure, so pick the new one up quickly.
                    thread::sleep(Duration::from_millis(if result.is_ok() { 50 } else { 2000 }));
                }
            })
            .expect("failed to start a thread");
        let silent = this.silent.clone();
        gtk::glib::spawn_future_local(async move {
            while let Ok(value) = receiver.recv().await {
                silent.set(value);
            }
        });
        this
    }

    /// The latest bars, from left to right.
    pub fn bars(&self) -> Bars {
        *lock(&self.bars)
    }
}

/// Records until the default output changes (`Ok`) or the server goes away (`Err`).
fn record(bars: &Mutex<Bars>, silent: &async_channel::Sender<bool>) -> Result<(), String> {
    let mut session = Session::connect("abs-bar visualizer")?;
    let sink = session.default_sink()?;
    let spec = Spec { format: Format::FLOAT32NE, channels: CHANNELS as u8, rate: RATE };
    let mut stream =
        Stream::new(&mut session.context, "visualizer", &spec, None).ok_or("no stream")?;
    let unset = u32::MAX;
    let attr = BufferAttr {
        maxlength: unset,
        tlength: unset,
        prebuf: unset,
        minreq: unset,
        fragsize: (STEP_FRAMES * spec.frame_size()) as u32,
    };
    stream
        .connect_record(Some(&format!("{sink}.monitor")), Some(&attr), FlagSet::ADJUST_LATENCY)
        .map_err(message)?;

    // Set from the start: the default output may have changed before the subscription took effect.
    let server_changed = Rc::new(Cell::new(true));
    session.context.set_subscribe_callback(Some(Box::new({
        let changed = server_changed.clone();
        move |_, _, _| changed.set(true)
    })));
    session.context.subscribe(InterestMaskSet::SERVER, |_| {});

    let current = Rc::new(RefCell::new(None::<String>));
    let mut analyzer = Analyzer::new();
    let mut gate = Gate { silent: true, quiet_since: None };
    let mut samples = Vec::with_capacity(4 * STEP_FRAMES * CHANNELS);
    let mut last_audio = Instant::now();
    loop {
        if server_changed.take() {
            let current = current.clone();
            session.context.introspect().get_server_info(move |info| {
                *current.borrow_mut() =
                    info.default_sink_name.as_ref().map(|name| name.to_string());
            });
        }
        // While hidden there is nothing to animate: sleep until the server has something to say.
        let timeout = (!gate.silent).then_some(MicroSeconds(10_000));
        session.wait(timeout)?;
        if silent.is_closed() {
            return Ok(());
        }
        if matches!(stream.get_state(), StreamState::Failed | StreamState::Terminated) {
            return Err("the recording stopped".into());
        }
        if current.borrow_mut().take().is_some_and(|name| name != sink) {
            return Ok(());
        }
        if stream.get_state() != StreamState::Ready {
            continue;
        }

        samples.clear();
        loop {
            match stream.peek().map_err(message)? {
                PeekResult::Empty => break,
                PeekResult::Hole(_) => {}
                PeekResult::Data(data) => samples.extend(
                    data.as_chunks::<4>()
                        .0
                        .iter()
                        .map(|bytes| f64::from(f32::from_ne_bytes(*bytes)) * 32_768.0),
                ),
            }
            stream.discard().map_err(message)?;
        }

        let now = Instant::now();
        if !samples.is_empty() {
            last_audio = now;
            if gate.silent && samples.iter().all(|&s| s == 0.0) {
                continue;
            }
        } else if gate.silent || now - last_audio < STARVED {
            continue;
        } else {
            samples.resize(STEP_FRAMES * CHANNELS, 0.0);
        }
        let frame = analyzer.execute(&mut samples);
        *lock(bars) = frame;
        if let Some(value) = gate.update(&frame, now) {
            silent.send_blocking(value).map_err(|e| e.to_string())?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Half a second of a tone in one channel.
    fn tone(analyzer: &mut Analyzer, hz: f64, channel: usize) -> Bars {
        let mut bars = [0.0; BARS];
        for step in 0..50 {
            let mut samples = vec![0.0; STEP_FRAMES * CHANNELS];
            for frame in 0..STEP_FRAMES {
                let t = (step * STEP_FRAMES + frame) as f64 / f64::from(RATE);
                samples[frame * CHANNELS + channel] =
                    20_000.0 * (t * hz * std::f64::consts::TAU).sin();
            }
            bars = analyzer.execute(&mut samples);
        }
        bars
    }

    fn loudest(bars: &Bars) -> usize {
        (0..BARS).max_by(|&a, &b| bars[a].total_cmp(&bars[b])).unwrap()
    }

    #[test]
    fn channels_mirror_around_the_middle() {
        let half = BARS / 2;
        assert_eq!(loudest(&tone(&mut Analyzer::new(), 60.0, 0)), half - 1);
        assert_eq!(loudest(&tone(&mut Analyzer::new(), 60.0, 1)), half);
        assert_eq!(loudest(&tone(&mut Analyzer::new(), 8_000.0, 0)), 0);
        assert_eq!(loudest(&tone(&mut Analyzer::new(), 8_000.0, 1)), BARS - 1);
    }

    #[test]
    fn bars_stay_in_range_and_fall_back_to_zero() {
        let mut analyzer = Analyzer::new();
        let loud = tone(&mut analyzer, 440.0, 0);
        assert!(loud.iter().all(|bar| (0.0..=1.0).contains(bar)));
        assert!(loud.iter().any(|&bar| bar > 0.3), "{loud:?}");
        let mut quiet = loud;
        for _ in 0..200 {
            quiet = analyzer.execute(&mut vec![0.0; STEP_FRAMES * CHANNELS]);
        }
        assert!(quiet.iter().all(|&bar| bar <= EPSILON), "{quiet:?}");
    }

    #[test]
    fn long_input_is_not_a_problem() {
        let bars = Analyzer::new().execute(&mut vec![1000.0; STEP_FRAMES * CHANNELS * 100 + 6]);
        assert!(bars.iter().all(|bar| (0.0..=1.0).contains(bar)));
    }

    #[test]
    fn gate_opens_at_once_and_closes_after_a_pause() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let (quiet, mut loud) = ([0.0; BARS], [0.0; BARS]);
        loud[3] = 0.5;
        let mut gate = Gate { silent: true, quiet_since: None };
        assert_eq!(gate.update(&quiet, at(0)), None);
        assert_eq!(gate.update(&loud, at(10)), Some(false));
        assert_eq!(gate.update(&quiet, at(20)), None);
        assert_eq!(gate.update(&loud, at(2900)), None);
        assert_eq!(gate.update(&quiet, at(3000)), None);
        assert_eq!(gate.update(&quiet, at(5999)), None);
        assert_eq!(gate.update(&quiet, at(6000)), Some(true));
    }
}
