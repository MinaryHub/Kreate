//! Intel Open Image Denoise, for a finished render and for a view at rest.
//!
//! The path tracer's own filter (`denoise`) is an edge-avoiding blur: right
//! for a view that is being turned, and visibly a blur on a picture someone
//! looks at — fine texture and soft shading run together. OIDN is a network
//! trained on path-traced pictures: it takes the noisy light, the first
//! surface's colour and its normal, and gives back the picture the samples
//! were converging to. It is what every production renderer ships.
//!
//! # Loaded when it is there, not linked
//!
//! OIDN is a native library of some tens of megabytes, with a device module
//! per kind of hardware. Linking it would make it a build dependency on every
//! platform and every developer's machine; loading it makes it an install
//! option. So it is looked for — beside the executable first, then under
//! `KREATE_OIDN` (the library file, or the folder holding it), then wherever
//! the platform looks — and when it is not found a render is filtered as it
//! always was. [`available`] says which.
//!
//! # On the graphics card where it can
//!
//! The same picture takes a card some hundredths of a second and a processor
//! some seconds, so the fastest device there is does the work — OIDN's own
//! choice, by which of its device modules load. A card can fail where the
//! processor does not: its memory full of the very scene being rendered, a
//! driver older than the module wants. The picture is then done on the
//! processor, and after [`GIVE_UP`] in a row the card is left alone until
//! [`rest`].
//!
//! # Made once for a size
//!
//! Making a filter — reading the network, laying out its memory — takes longer
//! than running it. The filters are kept for the next picture of that size —
//! an animation's frames, a view that is cleaned again as it refines — and for
//! the size before it, so that two views do not take turns throwing out each
//! other's. What they hold is given back by [`rest`].
//!
//! Only the C API's stable core is used (devices, buffers, the "RT" filter),
//! which has not changed since OIDN 2.0.

use std::ffi::{c_char, c_int, c_void, CStr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

type Device = *mut c_void;
type Filter = *mut c_void;
type Buffer = *mut c_void;
type Monitor = unsafe extern "C" fn(*mut c_void, f64) -> bool;

const DEVICE_TYPE_DEFAULT: c_int = 0;
const DEVICE_TYPE_CPU: c_int = 1;
/// On the device's own side: a card reads and writes nothing across the bus
/// while the network runs.
const STORAGE_DEVICE: c_int = 2;
const FORMAT_FLOAT3: c_int = 3;
const QUALITY_BALANCED: c_int = 5;
const QUALITY_HIGH: c_int = 6;

/// What calls the picture being cleaned off, when it can be. One at a time is.
static CALLED_OFF: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);

fn called_off() -> bool {
    CALLED_OFF
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|flag| flag.load(Ordering::Relaxed))
}

/// OIDN asks now and then whether to go on.
unsafe extern "C" fn go_on(_: *mut c_void, _done: f64) -> bool {
    !called_off()
}

/// How many pictures in a row the fastest device may fail before the
/// processor does them all.
const GIVE_UP: u32 = 2;

/// The functions this uses, resolved once.
struct Api {
    // Kept alive for as long as the functions below may be called: the
    // library, and what was loaded ahead of it (see `load`).
    _library: libloading::Library,
    _ahead: Vec<libloading::Library>,
    new_device: unsafe extern "C" fn(c_int) -> Device,
    commit_device: unsafe extern "C" fn(Device),
    release_device: unsafe extern "C" fn(Device),
    device_error: unsafe extern "C" fn(Device, *mut *const c_char) -> c_int,
    device_int: unsafe extern "C" fn(Device, *const c_char) -> c_int,
    new_buffer: unsafe extern "C" fn(Device, usize, c_int) -> Buffer,
    write_buffer: unsafe extern "C" fn(Buffer, usize, usize, *const c_void),
    read_buffer: unsafe extern "C" fn(Buffer, usize, usize, *mut c_void),
    release_buffer: unsafe extern "C" fn(Buffer),
    new_filter: unsafe extern "C" fn(Device, *const c_char) -> Filter,
    set_image: unsafe extern "C" fn(
        Filter,
        *const c_char,
        Buffer,
        c_int,
        usize,
        usize,
        usize,
        usize,
        usize,
    ),
    set_bool: unsafe extern "C" fn(Filter, *const c_char, bool),
    set_int: unsafe extern "C" fn(Filter, *const c_char, c_int),
    set_monitor: unsafe extern "C" fn(Filter, Option<Monitor>, *mut c_void),
    commit_filter: unsafe extern "C" fn(Filter),
    execute_filter: unsafe extern "C" fn(Filter),
    release_filter: unsafe extern "C" fn(Filter),
}

// The functions are plain C entry points; the library handle is only read.
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

/// The file names the library goes by, newest ABI first.
fn names() -> &'static [&'static str] {
    if cfg!(windows) {
        &["OpenImageDenoise.dll"]
    } else if cfg!(target_os = "macos") {
        &["libOpenImageDenoise.2.dylib", "libOpenImageDenoise.dylib"]
    } else {
        &["libOpenImageDenoise.so.2", "libOpenImageDenoise.so"]
    }
}

/// Where to look, in order: beside the executable, `KREATE_OIDN`, then the
/// bare name for the platform's own search.
fn candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|p| p.to_path_buf()))
    {
        for name in names() {
            out.push(dir.join(name));
            // A macOS bundle keeps its libraries beside the executable's
            // folder, in Frameworks.
            out.push(dir.join("../Frameworks").join(name));
        }
    }
    if let Some(given) = std::env::var_os("KREATE_OIDN").map(PathBuf::from) {
        if given.is_dir() {
            for name in names() {
                out.push(given.join(name));
            }
        } else {
            out.push(given);
        }
    }
    out.extend(names().iter().map(PathBuf::from));
    out
}

/// OIDN's own libraries beside `main` that it needs loaded first: its core
/// and Threading Building Blocks.
///
/// Its release builds look for them in `../lib` from their own folder, the
/// layout of its archive — not beside themselves, where a program ships
/// them. Loaded by full path first, they are already there by name when the
/// main library asks for them. (The release workflow also points them at
/// their own folder; this is for a copy made by hand.)
fn ahead_of(main: &std::path::Path) -> Vec<libloading::Library> {
    let Some(dir) = main.parent().filter(|d| !d.as_os_str().is_empty()) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<std::path::PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let lib = name.ends_with(".so.12")
                || name.ends_with(".dylib")
                || name.ends_with(".dll")
                || name.contains(".so.");
            lib && (name.starts_with("libtbb.")
                || name.starts_with("tbb12")
                || name.starts_with("libOpenImageDenoise_core")
                || name.starts_with("OpenImageDenoise_core"))
        })
        .collect();
    // TBB first: the core does not need it, the CPU device does.
    names.sort_by_key(|p| !p.to_string_lossy().contains("tbb"));
    names
        .iter()
        // SAFETY: as for the main library below.
        .filter_map(|p| unsafe { libloading::Library::new(p) }.ok())
        .collect()
}

fn load() -> Option<Api> {
    for path in candidates() {
        // A relative bare name is the platform's search; a path that does not
        // exist is not worth asking it about.
        if path.components().count() > 1 && !path.exists() {
            continue;
        }
        let ahead = ahead_of(&path);
        // SAFETY: loading runs the library's initialisers; OIDN's are its own
        // registration of device modules.
        let Ok(library) = (unsafe { libloading::Library::new(&path) }) else {
            continue;
        };
        if let Some(api) = resolve(library, ahead) {
            tracing::info!("denoising path-traced pictures with {}", path.display());
            return Some(api);
        }
    }
    None
}

fn resolve(library: libloading::Library, ahead: Vec<libloading::Library>) -> Option<Api> {
    // SAFETY: each symbol is looked up by its C name and given the signature
    // `oidn.h` declares for it.
    unsafe {
        macro_rules! sym {
            ($name:literal) => {
                *library.get($name).ok()?
            };
        }
        let api = Api {
            new_device: sym!(b"oidnNewDevice\0"),
            commit_device: sym!(b"oidnCommitDevice\0"),
            release_device: sym!(b"oidnReleaseDevice\0"),
            device_error: sym!(b"oidnGetDeviceError\0"),
            device_int: sym!(b"oidnGetDeviceInt\0"),
            new_buffer: sym!(b"oidnNewBufferWithStorage\0"),
            write_buffer: sym!(b"oidnWriteBuffer\0"),
            read_buffer: sym!(b"oidnReadBuffer\0"),
            release_buffer: sym!(b"oidnReleaseBuffer\0"),
            new_filter: sym!(b"oidnNewFilter\0"),
            set_image: sym!(b"oidnSetFilterImage\0"),
            set_bool: sym!(b"oidnSetFilterBool\0"),
            set_int: sym!(b"oidnSetFilterInt\0"),
            set_monitor: sym!(b"oidnSetFilterProgressMonitorFunction\0"),
            commit_filter: sym!(b"oidnCommitFilter\0"),
            execute_filter: sym!(b"oidnExecuteFilter\0"),
            release_filter: sym!(b"oidnReleaseFilter\0"),
            _library: library,
            _ahead: ahead,
        };
        Some(api)
    }
}

fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(load).as_ref()
}

/// Whether OIDN was found, and a picture can be filtered with it.
pub fn available() -> bool {
    api().is_some()
}

/// A path-traced picture to filter: scene-linear light, the first surface's
/// colour (white where a path met nothing) and its normal, one per pixel, in
/// rows from the top.
pub struct Noisy<'a> {
    pub width: usize,
    pub height: usize,
    pub color: &'a [[f32; 3]],
    pub albedo: &'a [[f32; 3]],
    pub normal: &'a [[f32; 3]],
}

/// How much trouble to go to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Care {
    /// A picture someone keeps: the full network, and the colours and normals
    /// that guide it cleaned first, so that edges out of focus and textures
    /// under few samples come out sharp.
    Finished,
    /// A view still refining, looked at for a moment and cleaned again: its
    /// guides as they are, which takes a quarter of the time.
    Passing,
}

/// The filters for one kind of care, in the order they run.
struct Chain {
    care: Care,
    filters: Vec<Filter>,
}

/// How many picture sizes a device is kept ready for.
const SIZES: usize = 2;

/// What a device keeps for pictures of one size.
struct Bench {
    size: (usize, usize),
    /// Light, colour and normal, each cleaned where it lies.
    images: [Buffer; 3],
    chains: Vec<Chain>,
}

/// One of OIDN's devices at work.
struct Denoiser {
    api: &'static Api,
    device: Device,
    on_processor: bool,
    /// The size asked for last is the last.
    benches: Vec<Bench>,
}

// SAFETY: OIDN's objects may be used from any thread, one at a time; they are
// only reached through `DEVICES`, which is locked for the length of a picture.
unsafe impl Send for Denoiser {}

impl Drop for Denoiser {
    fn drop(&mut self) {
        self.clear(0);
        // SAFETY: the device came from this API and is released once.
        unsafe { (self.api.release_device)(self.device) };
    }
}

impl Denoiser {
    /// The device of `kind`, ready to be given work.
    fn open(api: &'static Api, kind: c_int) -> Result<Self, String> {
        // SAFETY: as `oidn.h` documents: a new device is committed before
        // anything else is asked of it.
        unsafe {
            let device = (api.new_device)(kind);
            if device.is_null() {
                return Err("Open Image Denoise has no device here".into());
            }
            let mut opened = Self {
                api,
                device,
                on_processor: false,
                benches: Vec::new(),
            };
            (api.commit_device)(device);
            opened.check()?;
            let found = (api.device_int)(device, c"type".as_ptr());
            opened.on_processor = found == DEVICE_TYPE_CPU;
            tracing::info!(
                "denoising on {}",
                match found {
                    DEVICE_TYPE_CPU => "the processor",
                    2 => "the graphics card (SYCL)",
                    3 => "the graphics card (CUDA)",
                    4 => "the graphics card (HIP)",
                    5 => "the graphics card (Metal)",
                    _ => "a device of its own",
                }
            );
            Ok(opened)
        }
    }

    /// The device's complaint, if it has one.
    fn check(&self) -> Result<(), String> {
        let mut message: *const c_char = std::ptr::null();
        // SAFETY: `device` is live; the message, when set, is a C string the
        // device owns until its next call.
        let code = unsafe { (self.api.device_error)(self.device, &mut message) };
        if code == 0 {
            return Ok(());
        }
        Err(if message.is_null() {
            format!("OIDN error {code}")
        } else {
            // SAFETY: as above.
            unsafe { CStr::from_ptr(message) }
                .to_string_lossy()
                .into_owned()
        })
    }

    /// Gives back what was made for all sizes but the last `keep`.
    fn clear(&mut self, keep: usize) {
        let gone = self.benches.len().saturating_sub(keep);
        for bench in self.benches.drain(..gone) {
            // SAFETY: every handle came from this API and is released once.
            unsafe {
                for filter in bench.chains.iter().flat_map(|c| &c.filters) {
                    (self.api.release_filter)(*filter);
                }
                for image in bench.images.iter().filter(|b| !b.is_null()) {
                    (self.api.release_buffer)(*image);
                }
            }
        }
    }

    /// The images and filters for pictures of `size` cleaned with `care`, in
    /// the last bench: made unless they are there. An error gives everything
    /// back — out of memory, a device takes it from the other filters too.
    fn lay_out(&mut self, size: (usize, usize), care: Care) -> Result<(), String> {
        match self.benches.iter().position(|b| b.size == size) {
            Some(i) => {
                let bench = self.benches.remove(i);
                self.benches.push(bench);
            }
            None => self.clear(SIZES - 1),
        }
        let made = self.make(size, care);
        if made.is_err() {
            self.clear(0);
        }
        made
    }

    fn make(&mut self, size: (usize, usize), care: Care) -> Result<(), String> {
        let bytes = size.0 * size.1 * std::mem::size_of::<[f32; 3]>();
        if self.benches.last().is_none_or(|b| b.size != size) {
            // SAFETY: buffers of the device's; null is checked for next.
            let images = [(); 3]
                .map(|()| unsafe { (self.api.new_buffer)(self.device, bytes, STORAGE_DEVICE) });
            self.benches.push(Bench {
                size,
                images,
                chains: Vec::new(),
            });
            self.check()?;
        }
        let on_processor = self.on_processor;
        let Some(bench) = self
            .benches
            .last_mut()
            .filter(|b| b.images.iter().all(|i| !i.is_null()))
        else {
            return Err("no memory for the picture".into());
        };
        if bench.chains.iter().any(|c| c.care == care) {
            return Ok(());
        }
        let [color, albedo, normal] = bench.images;
        // What each filter reads, and the image it writes over.
        let plan: &[(&[(&CStr, Buffer)], Buffer)] = match care {
            Care::Finished => &[
                (&[(c"albedo", albedo)], albedo),
                (&[(c"normal", normal)], normal),
                (
                    &[(c"color", color), (c"albedo", albedo), (c"normal", normal)],
                    color,
                ),
            ],
            Care::Passing => &[(
                &[(c"color", color), (c"albedo", albedo), (c"normal", normal)],
                color,
            )],
        };
        // In the bench from the start, so that `clear` finds what was made
        // when one of them fails.
        bench.chains.push(Chain {
            care,
            filters: Vec::new(),
        });
        for (inputs, output) in plan {
            // SAFETY: the filter is this device's, its images as large as it
            // is told, and it is committed before it is run.
            unsafe {
                let filter = (self.api.new_filter)(self.device, c"RT".as_ptr());
                if filter.is_null() {
                    break;
                }
                if let Some(chain) = bench.chains.last_mut() {
                    chain.filters.push(filter);
                }
                let stride = std::mem::size_of::<[f32; 3]>();
                for (name, image) in inputs.iter().chain([&(c"output", *output)]) {
                    (self.api.set_image)(
                        filter,
                        name.as_ptr(),
                        *image,
                        FORMAT_FLOAT3,
                        size.0,
                        size.1,
                        0,
                        stride,
                        stride * size.0,
                    );
                }
                if inputs.len() > 1 {
                    (self.api.set_bool)(filter, c"hdr".as_ptr(), true);
                    (self.api.set_bool)(filter, c"cleanAux".as_ptr(), care == Care::Finished);
                }
                // The guides with all care take as long each as the picture
                // itself, and it comes out no better for it.
                let guide = inputs.len() == 1;
                let quality = if guide {
                    QUALITY_BALANCED
                } else {
                    QUALITY_HIGH
                };
                (self.api.set_int)(filter, c"quality".as_ptr(), quality);
                // Asking costs a card more than the answer is worth.
                if on_processor {
                    (self.api.set_monitor)(filter, Some(go_on), std::ptr::null_mut());
                }
                (self.api.commit_filter)(filter);
            }
        }
        let whole = bench
            .chains
            .last()
            .is_some_and(|c| c.filters.len() == plan.len());
        self.check()?;
        if whole {
            Ok(())
        } else {
            Err("no filter".into())
        }
    }

    /// `noisy` without its noise, into `out`; false when it was called off.
    fn clean(
        &mut self,
        noisy: &Noisy<'_>,
        care: Care,
        out: &mut [[f32; 3]],
    ) -> Result<bool, String> {
        self.lay_out((noisy.width, noisy.height), care)?;
        let Some(bench) = self.benches.last() else {
            return Err("no filter".into());
        };
        let bytes = std::mem::size_of_val(out);
        let done = 'work: {
            // SAFETY: the images hold `bytes` each, and so do the slices:
            // `denoise_into` checked them against the picture's size.
            unsafe {
                let sources = [noisy.color, noisy.albedo, noisy.normal];
                for (image, source) in bench.images.iter().zip(sources) {
                    (self.api.write_buffer)(*image, 0, bytes, source.as_ptr().cast());
                }
                for chain in bench.chains.iter().filter(|c| c.care == care) {
                    for filter in &chain.filters {
                        (self.api.execute_filter)(*filter);
                        // Asked first: called off, the device complains too.
                        let complaint = self.check();
                        if called_off() {
                            return Ok(false);
                        }
                        if let Err(e) = complaint {
                            break 'work Err(e);
                        }
                    }
                }
                (self.api.read_buffer)(bench.images[0], 0, bytes, out.as_mut_ptr().cast());
            }
            self.check()
        };
        if done.is_err() {
            self.clear(0);
        }
        done.map(|()| true)
    }
}

/// The devices in use: the fastest, and the processor when that fails.
struct Devices {
    fastest: Option<Denoiser>,
    processor: Option<Denoiser>,
    /// Pictures in a row the fastest device failed at.
    failures: u32,
}

static DEVICES: Mutex<Devices> = Mutex::new(Devices {
    fastest: None,
    processor: None,
    failures: 0,
});

/// Asked to rest while a picture was being cleaned: done when it is.
static TIRED: AtomicBool = AtomicBool::new(false);

impl Devices {
    fn clean(
        &mut self,
        api: &'static Api,
        noisy: &Noisy<'_>,
        care: Care,
        out: &mut [[f32; 3]],
    ) -> Result<bool, String> {
        if self.failures < GIVE_UP {
            let opened = match self.fastest.take() {
                Some(d) => Ok(d),
                None => Denoiser::open(api, DEVICE_TYPE_DEFAULT),
            };
            let failed = match opened {
                Ok(mut device) => match device.clean(noisy, care, out) {
                    Ok(whole) => {
                        self.failures = 0;
                        self.fastest = Some(device);
                        return Ok(whole);
                    }
                    // There is nothing else to try.
                    Err(e) if device.on_processor => return Err(e),
                    Err(e) => e,
                },
                Err(e) => e,
            };
            self.failures += 1;
            tracing::warn!("denoising: {failed}; the processor does this picture");
        }
        let processor = match &mut self.processor {
            Some(d) => d,
            none => none.insert(Denoiser::open(api, DEVICE_TYPE_CPU)?),
        };
        processor.clean(noisy, care, out)
    }

    fn rest(&mut self) {
        self.fastest = None;
        self.processor = None;
        self.failures = 0;
    }
}

/// The picture with its noise taken away. `Err` says why not — OIDN not
/// found, the images not the size they say, or the device's own complaint.
pub fn denoise(noisy: &Noisy<'_>) -> Result<Vec<[f32; 3]>, String> {
    let mut out = vec![[0.0f32; 3]; noisy.width * noisy.height];
    denoise_into(noisy, Care::Finished, &mut out)?;
    Ok(out)
}

/// [`denoise`] with as much `care` as asked, into a picture that is there.
pub fn denoise_into(noisy: &Noisy<'_>, care: Care, out: &mut [[f32; 3]]) -> Result<(), String> {
    denoise_unless(None, noisy, care, out).map(|_| ())
}

/// [`denoise_into`], given up soon after `off` is set: false when it was, and
/// `out` then holds nothing to look at.
pub fn denoise_unless(
    off: Option<&Arc<AtomicBool>>,
    noisy: &Noisy<'_>,
    care: Care,
    out: &mut [[f32; 3]],
) -> Result<bool, String> {
    let n = noisy.width * noisy.height;
    if n == 0
        || [
            noisy.color.len(),
            noisy.albedo.len(),
            noisy.normal.len(),
            out.len(),
        ] != [n; 4]
    {
        return Err("the images are not the size they say".into());
    }
    let api = api().ok_or("Open Image Denoise was not found")?;
    let mut devices = DEVICES.lock().unwrap_or_else(|e| e.into_inner());
    if off.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return Ok(false);
    }
    let watch = |flag| *CALLED_OFF.lock().unwrap_or_else(|e| e.into_inner()) = flag;
    watch(off.cloned());
    let done = devices.clean(api, noisy, care, out);
    watch(None);
    if TIRED.swap(false, Ordering::AcqRel) {
        devices.rest();
    }
    done
}

/// Gives back what the denoiser holds — on a card, memory the scene could use
/// — until the next picture. Never waits: a picture being cleaned is finished
/// first, and then the memory goes.
pub fn rest() {
    match DEVICES.try_lock() {
        Ok(mut devices) => devices.rest(),
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner().rest(),
        Err(std::sync::TryLockError::WouldBlock) => TIRED.store(true, Ordering::Release),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Grey with noise on it, and the guides of a flat wall.
    struct Wall {
        size: (usize, usize),
        color: Vec<[f32; 3]>,
        albedo: Vec<[f32; 3]>,
        normal: Vec<[f32; 3]>,
    }

    impl Wall {
        fn new(width: usize, height: usize, light: f32) -> Self {
            let mut state = 12345u32;
            let mut random = || {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as f32 / u32::MAX as f32
            };
            let n = width * height;
            Self {
                size: (width, height),
                color: (0..n).map(|_| [light * (0.5 + random()); 3]).collect(),
                albedo: vec![[0.8; 3]; n],
                normal: vec![[0.0, 0.0, 1.0]; n],
            }
        }

        fn noisy(&self) -> Noisy<'_> {
            Noisy {
                width: self.size.0,
                height: self.size.1,
                color: &self.color,
                albedo: &self.albedo,
                normal: &self.normal,
            }
        }
    }

    fn mean_and_spread(p: &[[f32; 3]]) -> (f32, f32) {
        let m = p.iter().map(|c| c[0]).sum::<f32>() / p.len() as f32;
        let s = (p.iter().map(|c| (c[0] - m).powi(2)).sum::<f32>() / p.len() as f32).sqrt();
        (m, s)
    }

    /// `out` is as bright as `wall` and much flatter.
    fn assert_cleaned(wall: &Wall, out: &[[f32; 3]]) {
        let ((m0, s0), (m1, s1)) = (mean_and_spread(&wall.color), mean_and_spread(out));
        assert!(
            (m1 - m0).abs() < 0.05 * m0,
            "brightness moved: {m0} to {m1}"
        );
        assert!(s1 < s0 * 0.3, "noise {s0} only came down to {s1}");
    }

    /// Whether there is an OIDN to test with.
    fn found() -> bool {
        if !available() {
            eprintln!("Open Image Denoise not found; skipping");
        }
        available()
    }

    /// A flat grey picture with noise on it comes back flatter, and as
    /// bright. Skipped where OIDN is not installed.
    #[test]
    fn noise_on_a_flat_picture_is_taken_away() {
        if !found() {
            return;
        }
        let wall = Wall::new(64, 64, 0.5);
        let out = denoise(&wall.noisy()).expect("denoises");
        assert_cleaned(&wall, &out);
    }

    /// The filters are kept from one picture to the next: a second picture
    /// must be cleaned from its own light, one of another size with filters
    /// of its own, and one after a rest with everything made again.
    #[test]
    fn one_picture_after_another_is_cleaned_from_its_own_light() {
        if !found() {
            return;
        }
        let mut out = Vec::new();
        for (width, height, light, care) in [
            (64, 48, 0.5, Care::Finished),
            (64, 48, 4.0, Care::Finished),
            (64, 48, 1.0, Care::Passing),
            (64, 48, 0.2, Care::Finished),
            (80, 32, 2.0, Care::Passing),
            (80, 32, 0.7, Care::Finished),
            (64, 48, 1.5, Care::Passing),
            (48, 48, 0.4, Care::Passing),
            (80, 32, 1.1, Care::Finished),
        ] {
            let wall = Wall::new(width, height, light);
            out.clear();
            out.resize(width * height, [0.0; 3]);
            denoise_into(&wall.noisy(), care, &mut out).expect("denoises");
            assert_cleaned(&wall, &out);
        }
        rest();
        let wall = Wall::new(80, 32, 3.0);
        out.fill([0.0; 3]);
        denoise_into(&wall.noisy(), Care::Finished, &mut out).expect("denoises after a rest");
        assert_cleaned(&wall, &out);
    }

    /// What the fastest device cannot do, the processor does.
    #[test]
    fn the_processor_takes_over() {
        if !found() {
            return;
        }
        let Some(api) = api() else { return };
        let mut devices = Devices {
            fastest: None,
            processor: None,
            failures: GIVE_UP,
        };
        let wall = Wall::new(64, 64, 1.0);
        let mut out = vec![[0.0; 3]; 64 * 64];
        // One picture at a time, as everywhere: see `CALLED_OFF`.
        let _others = DEVICES.lock().unwrap_or_else(|e| e.into_inner());
        devices
            .clean(api, &wall.noisy(), Care::Finished, &mut out)
            .expect("the processor cleans it");
        assert_cleaned(&wall, &out);
        assert!(
            devices.fastest.is_none(),
            "the fastest device was left alone"
        );
        assert!(devices.processor.as_ref().is_some_and(|d| d.on_processor));
        devices.rest();
        assert!(devices.processor.is_none());
        assert_eq!(devices.failures, 0, "a rest gives it another try");
    }

    /// Called off, a picture is given up — before it is begun and while the
    /// processor is at it — and the next one is cleaned as ever.
    #[test]
    fn a_picture_no_longer_wanted_is_given_up() {
        if !found() {
            return;
        }
        let Some(api) = api() else { return };
        let wall = Wall::new(512, 512, 1.0);
        let mut out = vec![[0.0; 3]; 512 * 512];
        let off = Arc::new(AtomicBool::new(true));
        let done = denoise_unless(Some(&off), &wall.noisy(), Care::Finished, &mut out);
        assert_eq!(done, Ok(false));

        let mut device = Denoiser::open(api, DEVICE_TYPE_CPU).expect("the processor");
        // No other test's picture is under way while this one's flag is up.
        let _others = DEVICES.lock().unwrap_or_else(|e| e.into_inner());
        *CALLED_OFF.lock().unwrap() = Some(off.clone());
        let done = device.clean(&wall.noisy(), Care::Finished, &mut out);
        assert_eq!(done, Ok(false));
        off.store(false, Ordering::Relaxed);
        let done = device.clean(&wall.noisy(), Care::Finished, &mut out);
        *CALLED_OFF.lock().unwrap() = None;
        assert_eq!(done, Ok(true));
        assert_cleaned(&wall, &out);
    }

    #[test]
    fn a_picture_of_the_wrong_size_is_refused() {
        let one = [[0.0f32; 3]; 1];
        let r = denoise(&Noisy {
            width: 2,
            height: 2,
            color: &one,
            albedo: &one,
            normal: &one,
        });
        assert!(r.is_err());
    }
}
