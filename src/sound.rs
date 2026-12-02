//! Short interface sounds (move, select, back), synthesised at start-up so there are no audio
//! files to ship or license. They play through the default audio device, mixed with whatever
//! else is playing (mpv included), and can be turned off in Settings.

use rodio::buffer::SamplesBuffer;
use rodio::{DeviceSinkBuilder, MixerDeviceSink};
use std::num::NonZero;

const RATE: u32 = 48_000;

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

pub struct Sounds {
    enabled: bool,
    volume: f32,
    sink: Option<MixerDeviceSink>,
    failed: bool,
    buffers: [Vec<f32>; 3],
}

impl Sounds {
    pub fn new(enabled: bool, volume: f32) -> Self {
        let mut s = Sounds { enabled, volume, sink: None, failed: false, buffers: Default::default() };
        s.synth();
        s
    }

    pub fn set(&mut self, enabled: bool, volume: f32) {
        self.enabled = enabled;
        if (volume - self.volume).abs() > f32::EPSILON {
            self.volume = volume;
            self.synth();
        }
    }

    fn synth(&mut self) {
        let v = self.volume.clamp(0.0, 1.0);
        self.buffers = [
            tone(&[(1760.0, 0.030)], 0.22 * v),                 // move: a soft high tick
            tone(&[(784.0, 0.045), (1175.0, 0.075)], 0.30 * v), // select: rising two notes
            tone(&[(1175.0, 0.040), (784.0, 0.065)], 0.26 * v), // back: falling two notes
        ];
    }

    pub fn play(&mut self, sfx: Sfx) {
        if !self.enabled || self.failed || self.volume <= 0.0 {
            return;
        }
        if self.sink.is_none() {
            match DeviceSinkBuilder::open_default_sink() {
                Ok(mut sink) => {
                    sink.log_on_drop(false);
                    self.sink = Some(sink);
                }
                Err(e) => {
                    eprintln!("[sound] no audio device, interface sounds off: {e}");
                    self.failed = true;
                    return;
                }
            }
        }
        let data = self.buffers[sfx as usize].clone();
        if let Some(sink) = &self.sink {
            sink.mixer().add(SamplesBuffer::new(NonZero::new(1).unwrap(), NonZero::new(RATE).unwrap(), data));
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
    fn sfx_names() {
        assert_eq!(Sfx::from_name("select"), Some(Sfx::Select));
        assert_eq!(Sfx::from_name("nope"), None);
    }
}
