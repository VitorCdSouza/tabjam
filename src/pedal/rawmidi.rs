//! The pedal's USB MIDI port through ALSA rawmidi (the system's libasound, loaded at run time), opened non-blocking:
//! the pedal only ever answers requests, so reads happen inline while a request waits for its reply.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::time::{Duration, Instant};

/// What the pedal client needs from a MIDI port: whole SysEx messages out and in.
pub trait PedalPort: Send {
    fn name(&self) -> String;
    fn send(&mut self, sysex: &[u8]) -> Result<(), String>;
    // the next complete SysEx message, without F0 and F7, or None when none arrives in time.
    fn receive(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, String>;
    // drops whatever came in unasked, so the next reply is the one to the next request.
    fn discard(&mut self) -> Result<(), String>;
}

const NON_BLOCK: c_int = 0x0002;
const EAGAIN: isize = -11;

pub struct AlsaRawMidi {
    lib: libloading::Library,
    input: *mut c_void,
    output: *mut c_void,
    pending: Vec<u8>,
    name: String,
}

unsafe impl Send for AlsaRawMidi {}

type ReadWrite = unsafe extern "C" fn(*mut c_void, *mut u8, usize) -> isize;

impl AlsaRawMidi {
    pub fn open(port: &str) -> Result<AlsaRawMidi, String> {
        unsafe {
            let lib = libloading::Library::new("libasound.so.2").map_err(|e| format!("libasound: {e}"))?;
            let open: libloading::Symbol<unsafe extern "C" fn(*mut *mut c_void, *mut *mut c_void, *const c_char, c_int) -> c_int> =
                lib.get(b"snd_rawmidi_open\0").map_err(|e| e.to_string())?;
            let (mut input, mut output) = (std::ptr::null_mut(), std::ptr::null_mut());
            let name = CString::new(port).map_err(|e| e.to_string())?;
            let rc = open(&mut input, &mut output, name.as_ptr(), NON_BLOCK);
            let mut midi = AlsaRawMidi { lib, input: std::ptr::null_mut(), output: std::ptr::null_mut(), pending: vec![], name: port.into() };
            if rc < 0 {
                return Err(format!("{port}: {}", midi.error(rc as isize)));
            }
            midi.input = input;
            midi.output = output;
            Ok(midi)
        }
    }

    fn error(&self, code: isize) -> String {
        unsafe {
            match self.lib.get::<unsafe extern "C" fn(c_int) -> *const c_char>(b"snd_strerror\0") {
                Ok(f) => CStr::from_ptr(f(code as c_int)).to_string_lossy().into_owned(),
                Err(_) => code.to_string(),
            }
        }
    }

    fn call(&self, name: &[u8]) -> ReadWrite {
        unsafe { *self.lib.get::<ReadWrite>(name).expect("libasound rawmidi") }
    }

    // the card whose name has `name_part` and that carries a MIDI port, as `hw:N,0,0`. TABJAM_PEDAL_PORT overrides
    // the search.
    pub fn find_port() -> Option<String> {
        if let Ok(forced) = std::env::var("TABJAM_PEDAL_PORT")
            && !forced.is_empty()
        {
            return Some(forced);
        }
        let cards = std::fs::read_to_string("/proc/asound/cards").ok()?;
        // " 4 [Device         ]: USB-Audio - USB Composite Device", then a second line with the long name.
        let mut card: Option<u32> = None;
        for line in cards.lines() {
            let trimmed = line.trim_start();
            if let Some((n, rest)) = trimmed.split_once(' ')
                && rest.trim_start().starts_with('[')
                && let Ok(n) = n.parse()
            {
                card = Some(n);
            }
            if let Some(n) = card
                && line.to_lowercase().contains("usb composite device")
                && std::path::Path::new(&format!("/proc/asound/card{n}/midi0")).exists()
            {
                return Some(format!("hw:{n},0,0"));
            }
        }
        None
    }

    // reads what is waiting; false when nothing was.
    fn fill(&mut self) -> Result<bool, String> {
        let mut buffer = [0u8; 1024];
        let n = unsafe { self.call(b"snd_rawmidi_read\0")(self.input, buffer.as_mut_ptr(), buffer.len()) };
        if n == EAGAIN || n == 0 {
            return Ok(false);
        }
        if n < 0 {
            return Err(format!("{}: {}", self.name, self.error(n)));
        }
        // realtime bytes may sit anywhere, even inside a SysEx; they carry nothing here.
        self.pending.extend(buffer[..n as usize].iter().copied().filter(|b| *b < 0xF8));
        Ok(true)
    }

    fn take_message(&mut self) -> Option<Vec<u8>> {
        let Some(start) = self.pending.iter().position(|b| *b == 0xF0) else {
            self.pending.clear();
            return None;
        };
        let Some(end) = self.pending[start + 1..].iter().position(|b| *b == 0xF7).map(|e| e + start + 1) else {
            self.pending.drain(..start);
            return None;
        };
        // a message cut short is dropped: the last F0 before the F7 starts the whole one.
        let start = self.pending[..end].iter().rposition(|b| *b == 0xF0).unwrap_or(start);
        let message = self.pending[start + 1..end].to_vec();
        self.pending.drain(..=end);
        Some(message)
    }
}

impl PedalPort for AlsaRawMidi {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn send(&mut self, sysex: &[u8]) -> Result<(), String> {
        let write = self.call(b"snd_rawmidi_write\0");
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut sent = 0;
        while sent < sysex.len() {
            let n = unsafe { write(self.output, sysex.as_ptr().add(sent) as *mut u8, sysex.len() - sent) };
            if n == EAGAIN {
                if Instant::now() > deadline {
                    return Err("a porta MIDI não aceitou o envio".into());
                }
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
            if n < 0 {
                return Err(format!("{}: {}", self.name, self.error(n)));
            }
            sent += n as usize;
        }
        Ok(())
    }

    fn receive(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, String> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(message) = self.take_message() {
                return Ok(Some(message));
            }
            if !self.fill()? {
                if Instant::now() >= deadline {
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    fn discard(&mut self) -> Result<(), String> {
        while self.fill()? {}
        self.pending.clear();
        Ok(())
    }
}

impl Drop for AlsaRawMidi {
    fn drop(&mut self) {
        unsafe {
            if let Ok(close) = self.lib.get::<unsafe extern "C" fn(*mut c_void) -> c_int>(b"snd_rawmidi_close\0") {
                if !self.input.is_null() {
                    close(self.input);
                }
                if !self.output.is_null() {
                    close(self.output);
                }
            }
        }
    }
}
