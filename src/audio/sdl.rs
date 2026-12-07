//! The few SDL3 audio calls the app needs, from the system's libSDL3 at run time (on Windows, the SDL3.dll the .exe carries). SDL3 talks to PipeWire natively,
//! which gives every input of the pedalboard by name and a small device buffer.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::sync::OnceLock;

pub const DEFAULT_PLAYBACK: u32 = 0xFFFF_FFFF;
const INIT_AUDIO: u32 = 0x10;
const AUDIO_F32: c_int = 0x8120;
pub const RATE: i32 = 44100;

#[repr(C)]
struct AudioSpec {
    format: c_int,
    channels: c_int,
    freq: c_int,
}

type Callback = unsafe extern "C" fn(*mut c_void, *mut c_void, c_int, c_int);

struct Sdl {
    _lib: libloading::Library,
    init_sub_system: unsafe extern "C" fn(u32) -> bool,
    set_hint: unsafe extern "C" fn(*const c_char, *const c_char) -> bool,
    get_error: unsafe extern "C" fn() -> *const c_char,
    free: unsafe extern "C" fn(*mut c_void),
    get_recording_devices: unsafe extern "C" fn(*mut c_int) -> *mut u32,
    get_device_name: unsafe extern "C" fn(u32) -> *const c_char,
    open_stream: unsafe extern "C" fn(u32, *const AudioSpec, Callback, *mut c_void) -> *mut c_void,
    resume: unsafe extern "C" fn(*mut c_void) -> bool,
    put_data: unsafe extern "C" fn(*mut c_void, *const c_void, c_int) -> bool,
    get_data: unsafe extern "C" fn(*mut c_void, *mut c_void, c_int) -> c_int,
    destroy: unsafe extern "C" fn(*mut c_void),
}

static SDL: OnceLock<Result<Sdl, String>> = OnceLock::new();

fn load() -> Result<Sdl, String> {
    unsafe {
        let lib = open_library()?;
        macro_rules! sym {
            ($name:literal) => {
                *lib.get(concat!($name, "\0").as_bytes()).map_err(|e| format!("{}: {e}", $name))?
            };
        }
        let sdl = Sdl {
            init_sub_system: sym!("SDL_InitSubSystem"),
            set_hint: sym!("SDL_SetHint"),
            get_error: sym!("SDL_GetError"),
            free: sym!("SDL_free"),
            get_recording_devices: sym!("SDL_GetAudioRecordingDevices"),
            get_device_name: sym!("SDL_GetAudioDeviceName"),
            open_stream: sym!("SDL_OpenAudioDeviceStream"),
            resume: sym!("SDL_ResumeAudioStreamDevice"),
            put_data: sym!("SDL_PutAudioStreamData"),
            get_data: sym!("SDL_GetAudioStreamData"),
            destroy: sym!("SDL_DestroyAudioStream"),
            _lib: lib,
        };
        let hint = |k: &str, v: &str| {
            let (k, v) = (CString::new(k).unwrap(), CString::new(v).unwrap());
            (sdl.set_hint)(k.as_ptr(), v.as_ptr());
        };
        hint("SDL_APP_NAME", "TabJam");
        // 256 frames is ~6 ms at 44.1 kHz: low enough to play along, high enough not to crackle.
        hint("SDL_AUDIO_DEVICE_SAMPLE_FRAMES", "256");
        if !(sdl.init_sub_system)(INIT_AUDIO) {
            return Err(format!("SDL audio: {}", error(&sdl)));
        }
        Ok(sdl)
    }
}

#[cfg(not(windows))]
fn open_library() -> Result<libloading::Library, String> {
    unsafe { libloading::Library::new("libSDL3.so.0") }.map_err(|e| format!("libSDL3: {e}"))
}

// Windows has no system SDL3, so the .exe carries SDL3.dll inside it (TABJAM_SDL3_DLL names the file at build time)
// and writes it into the cache when the copy there is missing or another, so the .exe runs on its own.
#[cfg(windows)]
fn open_library() -> Result<libloading::Library, String> {
    static DLL: &[u8] = include_bytes!(env!("TABJAM_SDL3_DLL"));
    let path = crate::state::cache_dir().join("SDL3.dll");
    if std::fs::read(&path).ok().as_deref() != Some(DLL) {
        crate::state::write_atomic(&path, DLL).map_err(|e| format!("SDL3.dll: {e}"))?;
    }
    unsafe { libloading::Library::new(&path) }.map_err(|e| format!("SDL3.dll: {e}"))
}

fn error(sdl: &Sdl) -> String {
    unsafe { CStr::from_ptr((sdl.get_error)()).to_string_lossy().into_owned() }
}

// safe to call from any thread before opening a stream.
fn sdl() -> Result<&'static Sdl, String> {
    SDL.get_or_init(load).as_ref().map_err(Clone::clone)
}

pub fn recording_devices() -> Result<Vec<(u32, String)>, String> {
    let sdl = sdl()?;
    unsafe {
        let mut count = 0;
        let list = (sdl.get_recording_devices)(&mut count);
        if list.is_null() {
            return Ok(vec![]);
        }
        let ids = std::slice::from_raw_parts(list, count.max(0) as usize).to_vec();
        (sdl.free)(list.cast());
        Ok(ids
            .into_iter()
            .map(|id| {
                let name = (sdl.get_device_name)(id);
                let name = if name.is_null() { String::new() } else { CStr::from_ptr(name).to_string_lossy().into_owned() };
                (id, name)
            })
            .collect())
    }
}

type Handler = Box<dyn FnMut(&Sdl, *mut c_void, c_int) + Send>;

unsafe extern "C" fn trampoline(userdata: *mut c_void, stream: *mut c_void, additional: c_int, _total: c_int) {
    if additional <= 0 {
        return;
    }
    let handler = unsafe { &mut *(userdata as *mut Handler) };
    if let Ok(sdl) = sdl() {
        handler(sdl, stream, additional);
    }
}

/// An open SDL audio stream on one device, float stereo at 44.1 kHz; SDL converts whatever the device runs at (the
/// pedalboard is s24le 44.1 kHz). Dropping it stops the callbacks before freeing what they use.
pub struct Stream {
    ptr: *mut c_void,
    handler: *mut Handler,
}

unsafe impl Send for Stream {}

impl Stream {
    fn open(device: u32, handler: Handler) -> Result<Stream, String> {
        let sdl = sdl()?;
        let handler = Box::into_raw(Box::new(handler));
        let spec = AudioSpec { format: AUDIO_F32, channels: 2, freq: RATE };
        let ptr = unsafe { (sdl.open_stream)(device, &spec, trampoline, handler.cast()) };
        if ptr.is_null() {
            drop(unsafe { Box::from_raw(handler) });
            return Err(error(sdl));
        }
        Ok(Stream { ptr, handler })
    }

    /// Records from `device`: `take` gets the samples as they come, stereo interleaved.
    pub fn record(device: u32, mut take: impl FnMut(&[f32]) + Send + 'static) -> Result<Stream, String> {
        let mut scratch = vec![0f32; 8192];
        let stream = Stream::open(
            device,
            Box::new(move |sdl, stream, available| {
                let floats = available as usize / 4;
                if scratch.len() < floats {
                    scratch.resize(floats, 0.0);
                }
                let got = unsafe { (sdl.get_data)(stream, scratch.as_mut_ptr().cast(), available) };
                if got > 0 {
                    take(&scratch[..got as usize / 4]);
                }
            }),
        )?;
        stream.resume();
        Ok(stream)
    }

    /// Plays on the default output: `fill` writes the samples asked for, stereo interleaved.
    pub fn play(mut fill: impl FnMut(&mut [f32]) + Send + 'static) -> Result<Stream, String> {
        let mut scratch = vec![0f32; 8192];
        Stream::open(
            DEFAULT_PLAYBACK,
            Box::new(move |sdl, stream, bytes| {
                let floats = bytes as usize / 4;
                if scratch.len() < floats {
                    scratch.resize(floats, 0.0);
                }
                fill(&mut scratch[..floats]);
                unsafe { (sdl.put_data)(stream, scratch.as_ptr().cast(), (floats * 4) as c_int) };
            }),
        )
    }

    pub fn resume(&self) {
        if let Ok(sdl) = sdl() {
            unsafe { (sdl.resume)(self.ptr) };
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        if let Ok(sdl) = sdl() {
            unsafe { (sdl.destroy)(self.ptr) };
        }
        drop(unsafe { Box::from_raw(self.handler) });
    }
}
