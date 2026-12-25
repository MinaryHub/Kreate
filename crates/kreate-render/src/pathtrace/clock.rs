//! How long the device takes over a sample, told by its own clock.
//!
//! How long a frame took says little of it: a window waits for the screen, and
//! what a device was given is done some frames later. A view that is to go on
//! answering while it refines is given as much to trace as there is time for,
//! and that takes knowing how long a sample is.

use std::cell::Cell;
use std::sync::mpsc;

/// The two times a batch lies between, a tick each.
const TIMES: u64 = 2 * std::mem::size_of::<u64>() as u64;

pub(super) struct Clock {
    times: wgpu::QuerySet,
    resolved: wgpu::Buffer,
    /// The same, where the processor can read them.
    back: wgpu::Buffer,
    /// Seconds in one of the clock's ticks.
    tick: f64,
    /// How many pixels were given a sample between the two times, from when
    /// the device is told to note them until they are read; and in which of
    /// its `rounds`.
    between: Cell<Option<(f64, u32)>>,
    asked: bool,
    /// Counts the scenes and shaders there have been.
    round: u32,
    /// Seconds a pixel's sample takes.
    each: Option<f64>,
    /// What it is thought to take until it is known.
    thought: Option<f64>,
    done: (mpsc::Sender<Option<u64>>, mpsc::Receiver<Option<u64>>),
    /// The times could not be read: the device is gone, and nothing more is
    /// asked of it.
    lost: bool,
}

/// What is thought of a sample's time once another took `now`. A longer one is
/// believed at once, as what is given by it keeps the device from the screen;
/// a shorter one by half, a batch being now and then held up by something else.
fn settle(before: Option<f64>, now: f64) -> f64 {
    before.map_or(now, |before| now.max((before + now) * 0.5))
}

impl Clock {
    /// None where the device keeps no time.
    pub(super) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            return None;
        }
        let buffer = |label, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: TIMES,
                usage,
                mapped_at_creation: false,
            })
        };
        Some(Self {
            times: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("path trace times"),
                ty: wgpu::QueryType::Timestamp,
                count: 2,
            }),
            resolved: buffer(
                "path trace times",
                wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            ),
            back: buffer(
                "path trace times read back",
                wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            ),
            tick: f64::from(queue.get_timestamp_period()) * 1e-9,
            between: Cell::new(None),
            asked: false,
            round: 0,
            each: None,
            thought: None,
            done: mpsc::channel(),
            lost: false,
        })
    }

    /// Seconds a pixel's sample takes, once a batch has been timed.
    pub(super) fn each(&self) -> Option<f64> {
        self.each
    }

    /// The same, or what may be thought of it until then.
    pub(super) fn thought(&self) -> Option<f64> {
        self.each.or(self.thought)
    }

    /// Another scene, or another shader, which takes its own time: about as
    /// long as the last one, if it is much `like` that.
    pub(super) fn forget(&mut self, like: bool) {
        self.thought = self.thought().filter(|_| like);
        self.each = None;
        self.round = self.round.wrapping_add(1);
    }

    /// What pass `i` of `of` is to note: the first when it begins, the last
    /// when it ends. Nothing while the last times are still on their way.
    pub(super) fn notes(&self, i: u32, of: u32) -> Option<wgpu::ComputePassTimestampWrites<'_>> {
        let (first, last) = (i == 0, i + 1 == of);
        if self.lost || self.between.get().is_some() || !(first || last) {
            return None;
        }
        Some(wgpu::ComputePassTimestampWrites {
            query_set: &self.times,
            beginning_of_pass_write_index: first.then_some(0),
            end_of_pass_write_index: last.then_some(1),
        })
    }

    /// The passes are encoded: `pixels` were given a sample in them.
    pub(super) fn noted(&self, encoder: &mut wgpu::CommandEncoder, pixels: f64) {
        if self.lost || self.between.get().is_some() {
            return;
        }
        encoder.resolve_query_set(&self.times, 0..2, &self.resolved, 0);
        encoder.copy_buffer_to_buffer(&self.resolved, 0, &self.back, 0, TIMES);
        self.between.set(Some((pixels, self.round)));
    }

    /// Once a frame, before anything of it is encoded: takes up what has come
    /// back, and asks for what the last frame noted. Waits for nothing.
    pub(super) fn follow(&mut self) {
        while let Ok(ticks) = self.done.1.try_recv() {
            self.asked = false;
            self.lost |= ticks.is_none();
            if let (Some(ticks), Some((pixels, round))) = (ticks, self.between.take()) {
                if ticks > 0 && pixels > 0.0 && round == self.round {
                    self.each = Some(settle(self.each, ticks as f64 * self.tick / pixels));
                }
            }
        }
        if self.lost || self.asked || self.between.get().is_none() {
            return;
        }
        self.asked = true;
        let (back, done) = (self.back.clone(), self.done.0.clone());
        self.back
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |mapped| {
                let ticks = mapped.ok().map(|()| {
                    let times: [u64; 2] =
                        bytemuck::pod_read_unaligned(&back.slice(..).get_mapped_range());
                    back.unmap();
                    // A clock set back in between says nothing.
                    times[1].saturating_sub(times[0])
                });
                let _ = done.send(ticks);
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_longer_sample_is_believed_at_once_and_a_shorter_one_by_and_by() {
        assert_eq!(settle(None, 2.0), 2.0);
        assert_eq!(settle(Some(2.0), 10.0), 10.0);
        assert_eq!(settle(Some(10.0), 2.0), 6.0);
        let after = (0..8).fold(10.0, |each, _| settle(Some(each), 2.0));
        assert!((2.0..2.1).contains(&after), "{after}");
    }
}
