//! Short interface sounds (move, select, back), synthesised at start-up so there are no audio
//! files to ship or license. They play through the default audio device, mixed with whatever
//! else is playing (mpv included), and can be turned off in Settings.

use rodio::buffer::SamplesBuffer;
use rodio::{DeviceSinkBuilder, MixerDeviceSink};
use std::num::NonZero;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const RATE: u32 = 48_000;

/// A sound that waited longer than this for the audio device is dropped, not played late.
const STALE: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sfx {
    Move,
    Select,
    Back,
}

impl Sfx {
    pub fn from_name(name: &str) -> Option<Sfx> {
        Some(match name {
            "move" => Sfx::Move,
            "select" => Sfx::Select,
            "back" => Sfx::Back,
            _ => return None,
        })
    }
}

enum Msg {
    /// Open the device now, so the first key press does not wait for it.
    Warm,
    /// The sound output changed (a Bluetooth speaker, say): an open device keeps playing to the
    /// old one, so close it and open the default again.
    Reopen,
    Play(Vec<f32>, Instant),
}

/// The sounds, played on their own thread. Opening the audio device can take half a minute
/// on a Raspberry Pi (ALSA tries format after format through the plug and limiter chain), and
/// on the interface thread that froze the whole screen after start-up until it finished.
pub struct Sounds {
    enabled: bool,
    volume: f32,
    tx: Option<mpsc::Sender<Msg>>,
    buffers: [Vec<f32>; 3],
}

impl Sounds {
    pub fn new(enabled: bool, volume: f32) -> Self {
        let mut s = Sounds { enabled, volume, tx: None, buffers: Default::default() };
        s.synth();
        if s.on() {
            s.send(Msg::Warm);
        }
        s
    }

    pub fn set(&mut self, enabled: bool, volume: f32) {
        self.enabled = enabled;
        if (volume - self.volume).abs() > f32::EPSILON {
            self.volume = volume;
            self.synth();
        }
        if self.on() {
            self.send(Msg::Warm);
        }
    }

    fn on(&self) -> bool {
        self.enabled && self.volume > 0.0
    }

    fn synth(&mut self) {
        let v = self.volume.clamp(0.0, 1.0);
        self.buffers = [
            tone(&[(1760.0, 0.030)], 0.22 * v),                 // move: a soft high tick
            tone(&[(784.0, 0.045), (1175.0, 0.075)], 0.30 * v), // select: rising two notes
            tone(&[(1175.0, 0.040), (784.0, 0.065)], 0.26 * v), // back: falling two notes
        ];
    }

    /// Sound now goes somewhere else: the next sounds play there, not on the old output.
    pub fn reopen(&mut self) {
        if self.tx.is_some() || self.on() {
            self.send(Msg::Reopen);
        }
    }

    pub fn play(&mut self, sfx: Sfx) {
        if self.on() {
            self.send(Msg::Play(self.buffers[sfx as usize].clone(), Instant::now()));
        }
    }

    fn send(&mut self, msg: Msg) {
        if cfg!(test) {
            return; // no audio device in tests
        }
        let tx = self.tx.get_or_insert_with(|| {
            let (tx, rx) = mpsc::channel();
            let _ = std::thread::Builder::new().name("couchfin-sound".into()).spawn(move || worker(rx));
            tx
        });
        let _ = tx.send(msg);
    }
}

/// How long the output stays open after the last sound. An open output keeps a Bluetooth
/// speaker (and PipeWire's sink) busy, so it is let go when the menus are quiet.
const IDLE: Duration = Duration::from_secs(60);

fn worker(rx: mpsc::Receiver<Msg>) {
    let open = || match DeviceSinkBuilder::open_default_sink() {
        Ok(mut sink) => {
            sink.log_on_drop(false);
            Some(sink)
        }
        Err(e) => {
            eprintln!("[sound] no audio device, interface sounds off for now: {e}");
            None
        }
    };
    let play = |sink: &MixerDeviceSink, data: Vec<f32>| {
        sink.mixer().add(SamplesBuffer::new(NonZero::new(1).unwrap(), NonZero::new(RATE).unwrap(), data));
    };
    run(rx, open, play, IDLE);
}

/// The sound thread: opens the output when it's first needed, plays into it, and closes it
/// after `idle` without a sound (the next sound opens it again).
fn run<S>(rx: mpsc::Receiver<Msg>, open: impl Fn() -> Option<S>, play: impl Fn(&S, Vec<f32>), idle: Duration) {
    let mut sink: Option<S> = None;
    let mut tried = false;
    loop {
        let msg = match rx.recv_timeout(idle) {
            Ok(m) => m,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if sink.is_some() {
                    drop(sink.take());
                }
                tried = false;
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        match msg {
            Msg::Reopen => {
                drop(sink.take()); // let go of the old output before opening the new one
                sink = open();
                tried = true;
            }
            Msg::Warm if !tried => {
                sink = open();
                tried = true;
            }
            Msg::Warm => {}
            Msg::Play(data, at) => {
                if !tried {
                    sink = open();
                    tried = true;
                }
                if let Some(sink) = &sink
                    && at.elapsed() < STALE
                {
                    play(sink, data);
                }
            }
        }
    }
}

/// A sequence of short sine notes, each with a 3 ms attack and an exponential decay, so they
/// click softly instead of beeping.
fn tone(notes: &[(f32, f32)], amp: f32) -> Vec<f32> {
    let mut out = vec![];
    for &(freq, secs) in notes {
        let n = (secs * RATE as f32) as usize;
        let attack = (0.003 * RATE as f32) as usize;
        for i in 0..n {
            let t = i as f32 / RATE as f32;
            let env = if i < attack { i as f32 / attack as f32 } else { (-(t - 0.003) * 9.0 / secs).exp() };
            out.push((t * freq * std::f32::consts::TAU).sin() * env * amp);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tones_are_short_and_quiet() {
        let t = tone(&[(1000.0, 0.03)], 0.3);
        assert_eq!(t.len(), 1440);
        assert!(t.iter().all(|s| s.abs() <= 0.3));
        assert!(t.last().unwrap().abs() < 0.01, "ends near silence (no click)");
    }

    #[test]
    fn the_output_is_let_go_when_quiet_and_opened_again_for_the_next_sound() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        use std::sync::{Arc, Mutex};
        // a pretend output that counts how many are open
        struct Out(Arc<AtomicUsize>);
        impl Drop for Out {
            fn drop(&mut self) {
                self.0.fetch_sub(1, SeqCst);
            }
        }
        let open_now = Arc::new(AtomicUsize::new(0));
        let opened = Arc::new(AtomicUsize::new(0));
        let played = Arc::new(Mutex::new(0));
        let (tx, rx) = mpsc::channel();
        let (o, n, p) = (open_now.clone(), opened.clone(), played.clone());
        let t = std::thread::spawn(move || {
            run(
                rx,
                || {
                    o.fetch_add(1, SeqCst);
                    n.fetch_add(1, SeqCst);
                    Some(Out(o.clone()))
                },
                |_, _| *p.lock().unwrap() += 1,
                Duration::from_millis(100),
            )
        });
        // waits for the sound thread (a busy test machine can be slow to run it), up to 2 s
        let until = |what: &str, ok: &dyn Fn() -> bool| {
            let end = Instant::now() + Duration::from_secs(2);
            while !ok() {
                assert!(Instant::now() < end, "{what}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        tx.send(Msg::Play(vec![0.0], Instant::now())).unwrap();
        until("opened for the first sound", &|| *played.lock().unwrap() == 1);
        assert_eq!(open_now.load(SeqCst), 1);
        until("closed after a quiet while", &|| open_now.load(SeqCst) == 0);
        tx.send(Msg::Play(vec![0.0], Instant::now())).unwrap();
        until("played the next sound", &|| *played.lock().unwrap() == 2);
        assert_eq!((open_now.load(SeqCst), opened.load(SeqCst)), (1, 2), "opened again");
        drop(tx);
        t.join().unwrap();
        assert_eq!(open_now.load(SeqCst), 0);
    }

    #[test]
    fn sfx_names() {
        assert_eq!(Sfx::from_name("select"), Some(Sfx::Select));
        assert_eq!(Sfx::from_name("nope"), None);
    }
}
