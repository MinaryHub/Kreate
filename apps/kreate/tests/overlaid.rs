//! A dialog of Windows' own is shown when no message is left waiting. Its loop
//! runs within a handler of the window's events, and a window that has a frame
//! to draw must not keep it from getting there.
#![cfg(windows)]

use kreate::overlaid;
use std::ffi::c_void;
use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::platform::windows::EventLoopBuilderExtWindows;
use winit::window::{Window, WindowId};

#[repr(C)]
struct Message {
    window: *mut c_void,
    what: u32,
    a: usize,
    b: isize,
    time: u32,
    at: [i32; 2],
    more: u32,
}

#[link(name = "user32")]
extern "system" {
    fn PeekMessageW(m: *mut Message, of: *mut c_void, from: u32, to: u32, how: u32) -> i32;
    fn DispatchMessageW(m: *const Message) -> isize;
}

/// How many messages a loop such as a dialog's has to do with until none is
/// left waiting; no more than `most` of them.
fn until_quiet(most: u32) -> u32 {
    let mut n = 0;
    // SAFETY: a message is numbers, and is read where Windows wrote it.
    unsafe {
        let mut m: Message = std::mem::zeroed();
        while n < most && PeekMessageW(&mut m, std::ptr::null_mut(), 0, 0, 1) != 0 {
            DispatchMessageW(&m);
            n += 1;
        }
    }
    n
}

/// Far more than there are at any time.
const MOST: u32 = 1_000;

#[derive(Default)]
struct Shell {
    window: Option<Window>,
    /// What the loop within a handler came to.
    messages: Option<u32>,
    drawn_after: bool,
}

impl ApplicationHandler for Shell {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        // Out of sight and out of the way.
        let how = Window::default_attributes()
            .with_active(false)
            .with_decorations(false)
            .with_inner_size(PhysicalSize::new(8, 8))
            .with_position(PhysicalPosition::new(-20_000, -20_000));
        let window = event_loop.create_window(how).expect("a window");
        overlaid::watch(&window);
        window.request_redraw();
        self.window = Some(window);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let _handling = overlaid::Handling::begin();
        if !matches!(event, WindowEvent::RedrawRequested) {
            return;
        }
        if self.messages.is_some() {
            self.drawn_after = true;
            event_loop.exit();
            return;
        }
        // As while a render is under way: the next frame is asked for before
        // the dialog is opened.
        if let Some(window) = &self.window {
            window.request_redraw();
        }
        let messages = until_quiet(MOST);
        self.messages = Some(messages);
        if messages == MOST {
            event_loop.exit();
        }
    }
}

#[test]
fn a_dialog_over_a_window_with_a_frame_to_draw_is_shown() {
    let event_loop = EventLoop::builder()
        .with_any_thread(true)
        .build()
        .expect("an event loop");
    let mut shell = Shell::default();
    event_loop.run_app(&mut shell).expect("runs");
    let messages = shell.messages.expect("the window was painted");
    assert!(messages < MOST, "the window is never done being painted");
    assert!(shell.drawn_after, "the frame it had to draw was forgotten");
}
