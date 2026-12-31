//! The window while a dialog of the system's is over it.
//!
//! A question box and a file picker run a loop of their own inside the call
//! that opens them, with the window's event handler still under way. On
//! Windows, winit answers a paint that comes meanwhile by asking for another,
//! to be drawn when the handler is done — and that one comes at once, and the
//! next. Windows shows a dialog when no message is left waiting. So one that
//! was opened with a frame still to draw, as there always is while a render is
//! under way, was never seen, and held the window all the same: Kreate could
//! not be closed, and did not say why.
//!
//! So a paint that comes in the midst of a handler is told that all is
//! painted, and one is asked for when the handler is done.

pub use system::{watch, Handling};

#[cfg(windows)]
mod system {
    use std::cell::Cell;
    use std::ffi::c_void;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    #[link(name = "user32")]
    extern "system" {
        fn CallWindowProcW(to: isize, window: *mut c_void, what: u32, a: usize, b: isize) -> isize;
        fn DefWindowProcW(window: *mut c_void, what: u32, a: usize, b: isize) -> isize;
        fn RedrawWindow(
            window: *mut c_void,
            part: *const c_void,
            region: *const c_void,
            how: u32,
        ) -> i32;
        fn SetWindowLongPtrW(window: *mut c_void, which: i32, to: isize) -> isize;
    }

    const GWLP_WNDPROC: i32 = -4;
    const WM_PAINT: u32 = 0x000F;
    const RDW_INTERNALPAINT: u32 = 0x0002;

    thread_local! {
        /// The window, and what answered its messages before.
        static WATCHED: Cell<(isize, isize)> = const { Cell::new((0, 0)) };
        /// How many handlers are under way, one within another.
        static UNDER_WAY: Cell<u32> = const { Cell::new(0) };
        /// Whether a paint came meanwhile.
        static MISSED: Cell<bool> = const { Cell::new(false) };
    }

    /// Has the paints of `window`, which is this thread's, wait for its
    /// handlers.
    pub fn watch(window: &winit::window::Window) {
        let Ok(RawWindowHandle::Win32(handle)) = window.window_handle().map(|h| h.as_raw()) else {
            return;
        };
        let window = handle.hwnd.get();
        if WATCHED.get().0 == window {
            return;
        }
        // SAFETY: the window is there, and of this thread, as `answer` is a
        // window's procedure for as long as the program runs.
        let before = unsafe {
            SetWindowLongPtrW(
                window as *mut c_void,
                GWLP_WNDPROC,
                answer as *const () as isize,
            )
        };
        WATCHED.set((window, before));
    }

    extern "system" fn answer(window: *mut c_void, what: u32, a: usize, b: isize) -> isize {
        // SAFETY: what came is handed on as it came, to Windows or to who
        // answered the window's messages before.
        unsafe {
            if what == WM_PAINT && UNDER_WAY.get() > 0 {
                MISSED.set(true);
                return DefWindowProcW(window, what, a, b);
            }
            CallWindowProcW(WATCHED.get().1, window, what, a, b)
        }
    }

    /// Held by a handler of the window's events for as long as it runs.
    pub struct Handling(());

    impl Handling {
        pub fn begin() -> Self {
            UNDER_WAY.set(UNDER_WAY.get() + 1);
            Self(())
        }
    }

    impl Drop for Handling {
        fn drop(&mut self) {
            UNDER_WAY.set(UNDER_WAY.get() - 1);
            if UNDER_WAY.get() == 0 && MISSED.replace(false) {
                let window = WATCHED.get().0 as *mut c_void;
                // SAFETY: a window that is gone is refused, and nothing is
                // read through the null pointers.
                unsafe {
                    RedrawWindow(
                        window,
                        std::ptr::null(),
                        std::ptr::null(),
                        RDW_INTERNALPAINT,
                    )
                };
            }
        }
    }
}

#[cfg(not(windows))]
mod system {
    /// Nothing to see to: the dialogs of the other systems do not wait.
    pub fn watch(_window: &winit::window::Window) {}

    /// Held by a handler of the window's events for as long as it runs.
    pub struct Handling(());

    impl Handling {
        pub fn begin() -> Self {
            Self(())
        }
    }
}
