//! Waiting for the device on one thread without holding up the others.
//!
//! `Device::poll` told to wait keeps, for as long as it waits, a lock that
//! every submission needs. A render on a thread of its own would stop the
//! window's frames for the length of each of its batches. So here the waiting
//! is looking, and sleeping between looks.

use std::time::Duration;

/// Between looks: short beside a batch of samples, long beside a look.
const NAP: Duration = Duration::from_micros(500);

/// Until `done`, which the device's callbacks bring about — a buffer mapped,
/// a submission finished — or the reason it never will be.
pub fn until(device: &wgpu::Device, mut done: impl FnMut() -> bool) -> Result<(), String> {
    loop {
        device
            .poll(wgpu::PollType::Poll)
            .map_err(|e| format!("the graphics device did not answer: {e:?}"))?;
        if done() {
            return Ok(());
        }
        std::thread::sleep(NAP);
    }
}

/// Until the processor can read the first `bytes` of `buffer`.
pub fn mapped(device: &wgpu::Device, buffer: &wgpu::Buffer, bytes: u64) -> Result<(), String> {
    let (tell, told) = std::sync::mpsc::channel();
    buffer
        .slice(..bytes)
        .map_async(wgpu::MapMode::Read, move |mapped| {
            let _ = tell.send(mapped);
        });
    let mut mapped = None;
    until(device, || {
        mapped = told.try_recv().ok();
        mapped.is_some()
    })?;
    match mapped {
        Some(Err(e)) => Err(format!("the picture could not be read back: {e}")),
        _ => Ok(()),
    }
}

/// Until the device has done all of `submission`.
pub fn finished(device: &wgpu::Device, submission: &wgpu::SubmissionIndex) -> Result<(), String> {
    loop {
        match device.poll(wgpu::PollType::Wait {
            submission_index: Some(submission.clone()),
            timeout: Some(Duration::ZERO),
        }) {
            Ok(_) => return Ok(()),
            Err(wgpu::PollError::Timeout) => std::thread::sleep(NAP),
            Err(e) => return Err(format!("the graphics device did not answer: {e:?}")),
        }
    }
}
