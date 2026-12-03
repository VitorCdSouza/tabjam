//! The Tank-G panel's logic (docs/ui-handoff.md §7, §7.1) and "tuning automático" (§4.1): the worker that owns the
//! pedal, what the panel and the top bar's chip show, and the active song tab's tone in 9D. The drawing is in
//! pedal_view.rs.
//!
//! The pedal answers one request at a time and a request may wait a second for its reply, so a worker thread owns
//! the pedal and runs the panel's operations in order; the panel and the worker share what the panel shows. The
//! pedal sends nothing on its own, so while the panel is open or the tuning is on it polls once a second: the active
//! preset register for footswitch changes and bypass, and the live block for knobs turned in LIVE mode.
//!
//! The tuning is reconciled by the worker after every job: while it is on, the song is stopped, the pedal is not in
//! bypass and the active tab's tone is known, 9D holds that tone and sounds. A tone travels paired with the request
//! it was made for and is written only while that request is still the active one, and each level-matching step
//! carries the key of the tone it measured, so nothing that belongs to a tab in the back reaches 9D or its volume.
//! Nothing automatic writes any preset but 9D.

use std::collections::HashMap;
#[cfg(test)]
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use eframe::egui;

use super::{Toast, ToastAction, ToastKind};
use crate::audio::input::LevelMeter;
use crate::pedal::loudness::{self, Loudness, next_volume};
use crate::pedal::preset::{self, Block, Control, Preset};
use crate::pedal::rawmidi::{AlsaRawMidi, PedalPort};
use crate::pedal::sim::SimulatedTankG;
use crate::pedal::tankg::{self, PRESET_COUNT, PedalError, PedalResult, TankG, decode_register, from_table};
use crate::pedal::tone::{ToneAdvice, ToneAdvisor, ToneRequest, ToneSlotState};

#[path = "pedal_view.rs"]
mod view;

#[cfg(test)]
#[path = "pedal_tests.rs"]
mod tests;

/// "tuning automático" keeps the active tab's tone in 9D; nothing else writes there, and nothing automatic writes
/// anywhere else.
pub const TONE_SLOT: usize = PRESET_COUNT - 1;

// the threshold and IR a block gets when switched on without a remembered value.
fn on_default(offset: usize) -> Option<u8> {
    match offset {
        4 => Some(30),
        17 => Some(1),
        _ => None,
    }
}

type Job = Box<dyn FnOnce(&mut Worker) + Send>;
type PortOpener = Arc<dyn Fn() -> Option<Box<dyn PedalPort>> + Send + Sync>;

/// What the worker tells the window, as toasts.
enum Event {
    /// The tone of `request` is in 9D and sounds; `volume_known`: it got the volume it matched at before.
    ToneIn { request: ToneRequest, volume_known: bool },
    Info(String, String),
    Done(String, String),
    Failed(String, String),
}

/// A backup picked for "Restaurar", waiting for the inline confirmation: its file name, its bytes and the presets
/// that differ from the pedal's (9D left out).
pub struct RestoreOffer {
    pub name: String,
    pub backup: Vec<u8>,
    pub slots: Vec<usize>,
}

/// What the panel shows and the worker keeps up to date.
pub struct Shared {
    /// Firmware version and port name.
    pub connected: Option<(String, String)>,
    pub connecting: bool,
    pub table: Option<Vec<u8>>,
    pub live: Option<Preset>,
    pub register: Option<Vec<u8>>,
    pub sounding: Option<usize>,
    pub bypassed: bool,
    pub busy: bool,
    pub sending: bool,
    pub knobs_pending: bool,
    pub last_edit: Instant,
    backed_up: bool,
    pub tone_slot: ToneSlotState,
    /// The active song tab's request; None: no song, or a track the pedal does not play.
    pub active: Option<ToneRequest>,
    /// The active request's tone, once known. The pair is what gets written, and only while its request is `active`.
    tone: Option<(ToneRequest, ToneAdvice)>,
    /// The song stops (or counts in): tones wait (§4.1 step 5).
    pub audio_playing: bool,
    /// Whose tone 9D holds and sounds, as the app last wrote it, and the live block it left there. A preset loaded
    /// by hand, knobs moved on the pedal or a reconnection clear it, and the tone is written again.
    pub in_9d: Option<ToneRequest>,
    tone_live: Option<Preset>,
    // a write that failed is not retried in a loop: only after the next event (a new tab, the flag, a retry).
    tone_blocked: Option<String>,
    // the matched volume of 9D is remembered but not stored yet: storing reloads 9D, which waits for the song to stop.
    volume_unsaved: bool,
    /// The key of the tone whose volume the level matching is moving.
    pub matching: Option<String>,
    /// The tuning card's line: the level matching's progress.
    pub note: String,
    pub restore: Option<RestoreOffer>,
    events: Vec<Event>,
    remembered: HashMap<usize, u8>,
    queued: usize,
}

impl Shared {
    fn new(tone_slot: ToneSlotState) -> Shared {
        Shared {
            connected: None,
            connecting: false,
            table: None,
            live: None,
            register: None,
            sounding: None,
            bypassed: false,
            busy: false,
            sending: false,
            knobs_pending: false,
            last_edit: Instant::now() - Duration::from_secs(10),
            backed_up: false,
            tone_slot,
            active: None,
            tone: None,
            audio_playing: false,
            in_9d: None,
            tone_live: None,
            tone_blocked: None,
            volume_unsaved: false,
            matching: None,
            note: String::new(),
            restore: None,
            events: vec![],
            remembered: HashMap::new(),
            queued: 0,
        }
    }

    /// The sounding preset differs from what is stored. 9D never does: its knobs are the tuning's (§7.1).
    pub fn dirty(&self) -> bool {
        match (&self.table, &self.live, self.sounding) {
            (Some(_), _, Some(TONE_SLOT)) => false,
            (Some(t), Some(live), Some(s)) => !self.bypassed && from_table(t, s) != *live,
            _ => false,
        }
    }

    pub fn can_edit(&self) -> bool {
        self.connected.is_some() && !self.busy && self.sounding.is_some()
    }

    /// Knobs and switches: not in bypass (the pedal reads the live block as zeros) and never on 9D.
    pub fn can_edit_preset(&self) -> bool {
        self.can_edit() && !self.bypassed && self.sounding != Some(TONE_SLOT)
    }

    /// 9D sounds with the tuning on: the chip's "timbre da aba".
    pub fn auto_sounding(&self) -> bool {
        self.tone_slot.auto && self.sounding == Some(TONE_SLOT) && !self.bypassed
    }

    fn failed(&mut self, title: impl Into<String>, detail: impl Into<String>) {
        self.events.push(Event::Failed(title.into(), detail.into()));
    }

    fn done(&mut self, title: impl Into<String>, detail: impl Into<String>) {
        self.events.push(Event::Done(title.into(), detail.into()));
    }

    // which stored preset is sounding: the register's bank and letter, else the one stored preset equal to the live
    // block (`previous` breaks a tie). Unknown is None.
    fn identify(&self, live: &Preset, register: &[u8], previous: Option<usize>) -> Option<usize> {
        if let Some(slot) = decode_register(register).and_then(|r| r.slot) {
            return Some(slot);
        }
        let table = self.table.as_ref()?;
        let matches: Vec<usize> = (0..PRESET_COUNT).filter(|&s| from_table(table, s) == *live).collect();
        match matches.as_slice() {
            [one] => Some(*one),
            _ => previous.filter(|p| matches.contains(p)),
        }
    }
}

/// The worker's side: the pedal itself and how to reach it.
pub struct Worker {
    pedal: Option<TankG>,
    sh: Arc<Mutex<Shared>>,
    open_port: PortOpener,
    backup_dir: PathBuf,
    tone_slot_path: PathBuf,
    meter_on: Arc<AtomicBool>,
}

impl Worker {
    fn sh(&self) -> MutexGuard<'_, Shared> {
        self.sh.lock().unwrap()
    }

    fn pedal(&mut self) -> PedalResult<&mut TankG> {
        self.pedal.as_mut().ok_or_else(|| PedalError::Lost("desconectada".into()))
    }

    // after every job: the panel mirrors the client, and the tuning gets its chance.
    fn after_job(&mut self) {
        self.mirror();
        self.sync_tone();
    }

    // the client's idea of the sounding preset, mirrored for the panel.
    fn mirror(&mut self) {
        let (sounding, bypassed) = self.pedal.as_ref().map(|p| (p.sounding, p.bypassed)).unwrap_or((None, false));
        let mut sh = self.sh();
        sh.sounding = sounding;
        if self.pedal.is_some() {
            sh.bypassed = bypassed;
        }
    }

    fn connect(&mut self, quiet: bool) {
        if self.pedal.is_some() {
            return;
        }
        self.sh().connecting = true;
        let result = (|| -> PedalResult<()> {
            let Some(port) = (self.open_port)() else {
                if !quiet {
                    self.sh().failed("Tank-G não encontrada", "Se ela está passada para a VM win11, devolva-a ao Linux.");
                }
                return Ok(());
            };
            let mut pedal = TankG::connect(port)?;
            let table = pedal.read_table()?;
            let register = pedal.read_register()?;
            let bypassed = decode_register(&register).is_some_and(|r| r.bypassed);
            pedal.bypassed = bypassed;
            // in bypass the letter is gone and the live block reads zeros: the preset is unknown until one is loaded.
            let live = if bypassed { None } else { Some(pedal.read_live()?) };
            let mut sh = self.sh();
            sh.table = Some(table);
            pedal.sounding = live.as_ref().and_then(|l| sh.identify(l, &register, None));
            sh.connected = Some((pedal.version.clone(), pedal.port_name()));
            sh.backed_up = false;
            sh.bypassed = bypassed;
            sh.live = live;
            sh.register = Some(register);
            sh.sounding = pedal.sounding;
            // what 9D holds is not known any more: the tuning checks it again.
            sh.in_9d = None;
            sh.tone_blocked = None;
            drop(sh);
            self.pedal = Some(pedal);
            Ok(())
        })();
        if let Err(e) = result {
            self.disconnect();
            if !quiet {
                self.sh().failed("A pedaleira não conectou", e.to_string());
            }
        }
        self.sh().connecting = false;
    }

    fn disconnect(&mut self) {
        self.pedal = None;
        let mut sh = self.sh();
        sh.connected = None;
        sh.live = None;
        sh.table = None;
        sh.register = None;
        sh.sounding = None;
        sh.bypassed = false;
        sh.in_9d = None;
        sh.tone_live = None;
        sh.matching = None;
        sh.restore = None;
    }

    fn lost(&mut self, e: &PedalError) {
        if let PedalError::Lost(why) = e {
            self.disconnect();
            self.sh().failed("Perdeu a pedaleira", why.clone());
        } else {
            self.sh().failed("A pedaleira recusou", e.to_string());
        }
    }

    fn quiet_since_edit(&self) -> bool {
        let sh = self.sh();
        !sh.busy && !sh.sending && sh.last_edit.elapsed() >= Duration::from_millis(1500)
    }

    fn save_flag(&self, sh: &Shared) {
        sh.tone_slot.save(&self.tone_slot_path);
    }

    fn poll(&mut self) {
        if self.pedal.is_none() || !self.quiet_since_edit() {
            return;
        }
        let result = (|| -> PedalResult<()> {
            let pedal = self.pedal()?;
            let register = pedal.read_register()?;
            let decoded = decode_register(&register);
            let bypassed = decoded.is_some_and(|r| r.bypassed);
            // in bypass the live block reads zeros; the panel keeps showing the preset's values.
            let live = if bypassed { None } else { Some(pedal.read_live()?) };
            if !self.quiet_since_edit() {
                return Ok(());
            }
            let previous = self.pedal.as_ref().and_then(|p| p.sounding);
            let mut sh = self.sh();
            if sh.register.as_deref() != Some(register.as_slice()) {
                // a footswitch changed the preset or went to bypass.
                sh.register = Some(register.clone());
                sh.bypassed = bypassed;
                let sounding = if let Some(l) = &live {
                    sh.identify(l, &register, previous)
                } else if previous.is_some_and(|b| Some(b / 4) != decoded.map(|d| d.bank)) {
                    None
                } else {
                    previous
                };
                // a preset chosen on the pedal works as one chosen in the grid (§4.1 step 6): 9D turns the tuning
                // on, any other preset turns it off.
                if let Some(s) = sounding.filter(|&s| Some(s) != previous && !bypassed) {
                    if s == TONE_SLOT && !sh.tone_slot.auto {
                        sh.tone_slot.auto = true;
                        if let Some(p) = previous.filter(|&p| p != TONE_SLOT) {
                            sh.tone_slot.back = Some(p);
                        }
                        self.save_flag(&sh);
                        sh.events.push(Event::Info("Tuning automático ligado".into(), "O pedal foi para o 9D.".into()));
                    } else if s != TONE_SLOT && sh.tone_slot.auto {
                        sh.tone_slot.auto = false;
                        sh.matching = None;
                        self.save_flag(&sh);
                        let detail = format!("O pedal foi para o {}.", preset::name(s));
                        sh.events.push(Event::Info("Tuning automático desligado".into(), detail));
                    }
                }
                drop(sh);
                let pedal = self.pedal()?;
                pedal.bypassed = bypassed;
                pedal.sounding = sounding;
                sh = self.sh();
                sh.sounding = sounding;
            }
            if let Some(l) = live {
                // knobs moved on the pedal while 9D plays the tab's tone: the tone is written again (§7.1).
                if sh.auto_sounding() && sh.in_9d.is_some() && sh.tone_live.as_ref() != Some(&l) {
                    sh.in_9d = None;
                    sh.matching = None;
                }
                sh.live = Some(l);
            }
            Ok(())
        })();
        if let Err(e) = result {
            self.lost(&e);
        }
    }

    // one pedal operation with the panel locked; a lost pedal disconnects. False when it failed.
    fn run(&mut self, op: impl FnOnce(&mut Worker) -> PedalResult<()>) -> bool {
        if self.pedal.is_none() || self.sh().busy {
            return false;
        }
        self.sh().busy = true;
        let result = op(self);
        self.mirror();
        let ok = result.is_ok();
        if let Err(e) = result {
            self.lost(&e);
        }
        self.sh().busy = false;
        ok
    }

    fn load(&mut self, slot: usize) -> PedalResult<()> {
        let pedal = self.pedal()?;
        pedal.load(slot)?;
        let live = pedal.read_live()?;
        let register = pedal.read_register()?;
        let mut sh = self.sh();
        sh.bypassed = false;
        sh.live = Some(live);
        sh.register = Some(register);
        Ok(())
    }

    // the tuning went off: back to the preset that sounded before 9D took over, if 9D is still the one sounding.
    fn tone_off(&mut self) -> PedalResult<()> {
        let back = self.sh().tone_slot.back.filter(|&b| b != TONE_SLOT);
        if let Some(back) = back
            && self.pedal()?.sounding == Some(TONE_SLOT)
        {
            self.load(back)?;
        }
        Ok(())
    }

    fn set_bypass(&mut self, on: bool) -> PedalResult<()> {
        let pedal = self.pedal()?;
        if on {
            pedal.bypass()?;
        } else {
            // the editor turns bypass off by loading the preset again, as stored.
            let slot = pedal.sounding.ok_or_else(|| PedalError::Refused("não sei qual preset está tocando".into()))?;
            pedal.load(slot)?;
            let live = pedal.read_live()?;
            self.sh().live = Some(live);
        }
        let register = self.pedal()?.read_register()?;
        let mut sh = self.sh();
        sh.bypassed = on;
        sh.register = Some(register);
        Ok(())
    }

    // the first write of a session to the stored presets goes after a copy of all 36.
    fn backup_once(&mut self) -> PedalResult<()> {
        if self.sh().backed_up {
            return Ok(());
        }
        let table = self.pedal()?.read_table()?;
        let path = self.backup_dir.join(format!("auto-{}.bin", crate::pedal::selftest::stamp()));
        std::fs::create_dir_all(&self.backup_dir)
            .and_then(|_| std::fs::write(&path, &table))
            .map_err(|e| PedalError::Refused(format!("backup automático: {e}")))?;
        self.sh().backed_up = true;
        Ok(())
    }

    // after a save the pedal sounds the stored slot: read back what it holds.
    fn after_store(&mut self) -> PedalResult<()> {
        let pedal = self.pedal()?;
        let table = pedal.read_table()?;
        let live = pedal.read_live()?;
        let register = pedal.read_register()?;
        let mut sh = self.sh();
        sh.table = Some(table);
        sh.live = Some(live);
        sh.register = Some(register);
        sh.bypassed = false;
        Ok(())
    }

    // the sounding sound stored in `slot`, by the user's hand: "Salvar em 1A", "Salvar 1A em 2C". Never 9D.
    fn save_live_to(&mut self, slot: usize) -> PedalResult<()> {
        if slot == TONE_SLOT {
            return Err(PedalError::Refused("o 9D é do tuning automático".into()));
        }
        let live = self.sh().live.clone().ok_or_else(|| PedalError::Refused("nada para gravar".into()))?;
        self.backup_once()?;
        self.pedal()?.save(slot, &live)?;
        self.after_store()
    }

    // "Copiar 9D para 2C" (§7.1): 9D's sound becomes a common preset, which then sounds, and the tuning goes off.
    fn copy_tone_slot(&mut self, target: usize) -> PedalResult<()> {
        if self.pedal()?.sounding != Some(TONE_SLOT) {
            return Err(PedalError::Refused("o 9D não está tocando".into()));
        }
        {
            let mut sh = self.sh();
            sh.tone_slot.auto = false;
            sh.matching = None;
            self.save_flag(&sh);
        }
        self.save_live_to(target)?;
        self.sh().done(format!("9D copiado para o {}", preset::name(target)), "O tuning automático foi desligado.");
        Ok(())
    }

    fn restore(&mut self, backup: Vec<u8>, slots: Vec<usize>) -> PedalResult<()> {
        // 9D is the tuning's: it is written again the next time the tuning is on (§7.1).
        let slots: Vec<usize> = slots.into_iter().filter(|&s| s != TONE_SLOT).collect();
        self.backup_once()?;
        for &s in &slots {
            self.pedal()?.store(s, &from_table(&backup, s))?;
        }
        let pedal = self.pedal()?;
        pedal.commit()?;
        // the sounding preset may have changed under it.
        if let Some(s) = pedal.sounding {
            pedal.load(s)?;
        }
        self.after_store()?;
        self.sh().done(format!("{} presets restaurados", slots.len()), "");
        Ok(())
    }

    // knob frames go out one at a time with the latest values: a slider drag sends what the pedal can take, never a
    // backlog.
    fn send_knobs(&mut self) {
        loop {
            let live = {
                let mut sh = self.sh();
                if !sh.knobs_pending || self.pedal.is_none() {
                    sh.sending = false;
                    sh.last_edit = Instant::now();
                    return;
                }
                sh.knobs_pending = false;
                sh.sending = true;
                sh.live.clone()
            };
            // 9D's knobs are the tuning's, never the panel's.
            let Some(live) = live.filter(|_| self.pedal.as_ref().is_some_and(|p| p.sounding != Some(TONE_SLOT))) else {
                continue;
            };
            if let Err(e) = self.pedal.as_mut().unwrap().write_knobs(&live) {
                self.sh().sending = false;
                self.lost(&e);
                return;
            }
        }
    }

    fn set_switch(&mut self, offset: usize, on: bool) {
        if self.pedal.as_ref().is_some_and(|p| p.sounding == Some(TONE_SLOT)) {
            return;
        }
        let result = self.pedal().and_then(|p| p.set_switch(offset, on));
        self.sh().last_edit = Instant::now();
        if let Err(e) = result {
            self.lost(&e);
        }
    }

    // ------------------------------------------------------------------ tuning automático

    // the reconciler: the active tab's tone into 9D when the tuning is on, the song is stopped, the pedal is not in
    // bypass and the tone is known, unless 9D already holds it and sounds.
    fn sync_tone(&mut self) {
        let todo = {
            let sh = self.sh();
            if self.pedal.is_none() || sh.table.is_none() || sh.busy || !sh.tone_slot.auto || sh.audio_playing || sh.bypassed {
                return;
            }
            match (&sh.tone, &sh.active) {
                (Some((request, tone)), Some(active))
                    if request == active
                        && sh.tone_blocked.as_ref() != Some(&request.key())
                        && (sh.in_9d.as_ref() != Some(request) || sh.sounding != Some(TONE_SLOT))
                        // a preset the poll cannot name (BANK± browsing) is not a reason to pull the pedal back.
                        && !(sh.sounding.is_none() && sh.in_9d.as_ref() == Some(request)) =>
                {
                    Some((request.clone(), tone.clone()))
                }
                _ => None,
            }
        };
        let Some((request, tone)) = todo else {
            self.tone_in_place();
            return;
        };
        let key = request.key();
        if !self.run(move |w| w.write_tone(request, tone)) {
            self.sh().tone_blocked = Some(key);
        }
    }

    // 9D already holds and sounds the active tab's tone: the matching picks up again if this tab's volume was never
    // found (it stops on a switch to another tab), and a volume found while the song played is stored now.
    fn tone_in_place(&mut self) {
        let store = {
            let mut sh = self.sh();
            let Some(active) = sh.active.clone() else { return };
            if sh.in_9d.as_ref() != Some(&active) || sh.sounding != Some(TONE_SLOT) || sh.audio_playing || sh.busy {
                return;
            }
            let known = sh.tone_slot.volumes.as_ref().is_some_and(|v| v.contains_key(&active.key()));
            if sh.matching.is_none() && !known && self.meter_on.load(Ordering::Relaxed) {
                sh.matching = Some(active.key());
            }
            std::mem::take(&mut sh.volume_unsaved)
        };
        if store {
            self.run(Worker::store_tone_volume);
        }
    }

    // the live volume of 9D into the stored 9D, while 9D sounds.
    fn store_tone_volume(&mut self) -> PedalResult<()> {
        let vol = preset::volume();
        let (live, table) = {
            let sh = self.sh();
            (sh.live.clone(), sh.table.clone())
        };
        let (Some(live), Some(table)) = (live, table) else { return Ok(()) };
        let stored = from_table(&table, TONE_SLOT);
        if stored[vol.offset] != live[vol.offset]
            && decode_register(&self.pedal()?.read_register()?).and_then(|r| r.slot) == Some(TONE_SLOT)
        {
            let mut target = stored.clone();
            target[vol.offset] = live[vol.offset];
            self.backup_once()?;
            self.pedal()?.save(TONE_SLOT, &target)?;
            self.after_store()?;
            let mut sh = self.sh();
            sh.tone_live = sh.live.clone();
        }
        Ok(())
    }

    // stores `tone` in 9D over 9D's own bytes 18–20 and loads 9D, if `request` is still the active tab's.
    fn write_tone(&mut self, request: ToneRequest, tone: ToneAdvice) -> PedalResult<()> {
        let (table, live, known) = {
            let sh = self.sh();
            // checked again here, in the job, not only where it was queued: the tab may have changed since.
            if sh.active.as_ref() != Some(&request) || !sh.tone_slot.auto || sh.audio_playing {
                return Ok(());
            }
            let known = sh.tone_slot.volumes.as_ref().and_then(|v| v.get(&request.key()).copied()).filter(|v| *v > 0);
            (sh.table.clone(), sh.live.clone(), known)
        };
        let Some(table) = table else { return Ok(()) };
        let (sounding, bypassed) = {
            let pedal = self.pedal()?;
            (pedal.sounding, pedal.bypassed)
        };
        if let Some(s) = sounding.filter(|&s| s != TONE_SLOT) {
            let mut sh = self.sh();
            if sh.tone_slot.back != Some(s) {
                sh.tone_slot.back = Some(s);
                sh.tone_slot.reference = None;
                self.save_flag(&sh);
            }
        }
        let stored = from_table(&table, TONE_SLOT);
        let mut target = tone.apply_to(&stored);
        let volume = preset::volume();
        // the volume the song matched at before, else 6 dB under Claude's: the matching raises it as the player plays,
        // rather than 9D starting loud.
        let metering = self.meter_on.load(Ordering::Relaxed);
        if let Some(v) = known {
            target[volume.offset] = volume.stored(v);
        } else if metering {
            target[volume.offset] = volume.stored(next_volume(volume.shown(&target), 6.0));
        }
        // looked at again just before the pedal is touched: a tab switch or play may have come in the meantime.
        {
            let sh = self.sh();
            if sh.active.as_ref() != Some(&request) || sh.audio_playing {
                return Ok(());
            }
        }
        if stored != target {
            self.backup_once()?;
            // the one automatic write to the stored presets, and it is always 9D.
            self.pedal()?.save(TONE_SLOT, &target)?;
        } else if sounding != Some(TONE_SLOT) || bypassed || live.as_ref() != Some(&target) {
            self.pedal()?.load(TONE_SLOT)?;
        } else {
            let mut sh = self.sh();
            sh.in_9d = Some(request);
            sh.tone_live = live;
            return Ok(());
        }
        self.after_store()?;
        let mut sh = self.sh();
        sh.tone_live = sh.live.clone();
        // a volume of the tone before that waited to be stored is gone with it; it is remembered per tab anyway.
        sh.volume_unsaved = false;
        sh.matching = metering.then(|| request.key());
        sh.note.clear();
        if sh.active.as_ref() == Some(&request) {
            sh.events.push(Event::ToneIn { request: request.clone(), volume_known: known.is_some() });
        }
        sh.in_9d = Some(request);
        Ok(())
    }

    // one step of the matching, on the live block, and only while 9D still sounds the tone it was measured on.
    fn set_tone_volume(&mut self, key: String, volume: i32, off: f64, back: String) -> PedalResult<()> {
        if !self.tone_is(&key) || decode_register(&self.pedal()?.read_register()?).and_then(|r| r.slot) != Some(TONE_SLOT) {
            return Ok(());
        }
        let Some(mut live) = self.sh().live.clone() else { return Ok(()) };
        live[preset::volume().offset] = preset::volume().stored(volume);
        self.pedal()?.write_knobs(&live)?;
        let mut sh = self.sh();
        sh.live = Some(live.clone());
        sh.tone_live = Some(live);
        sh.note = format!("Igualando o volume: {off:+.1} dB do {back}, volume {volume}.");
        Ok(())
    }

    // matched (or the knob is at its end): 9D keeps the volume, stored in 9D and remembered under the tone's key.
    fn keep_tone_volume(&mut self, key: String, back: String) -> PedalResult<()> {
        if !self.tone_is(&key) {
            return Ok(());
        }
        let vol = preset::volume();
        let live = {
            let mut sh = self.sh();
            sh.matching = None;
            sh.live.clone()
        };
        let Some(live) = live else { return Ok(()) };
        let volume = vol.shown(&live);
        {
            let mut sh = self.sh();
            sh.tone_slot.volumes.get_or_insert_default().insert(key, volume);
            self.save_flag(&sh);
        }
        // storing reloads 9D, a click in the middle of the song: while it plays the volume waits in the live block.
        if self.sh().audio_playing {
            self.sh().volume_unsaved = true;
        } else {
            self.store_tone_volume()?;
        }
        self.sh().note = format!("Volume igualado ao do {back}: {volume}.");
        Ok(())
    }

    // 9D holds and sounds the tone of `key`, and the matching is on it.
    fn tone_is(&self, key: &str) -> bool {
        let sh = self.sh();
        sh.in_9d.as_ref().is_some_and(|r| r.key() == key) && sh.matching.as_deref() == Some(key)
    }
}

// jobs go to the worker thread; in tests they wait in a queue that `pump` runs on the test's thread.
#[derive(Clone)]
enum Jobs {
    Thread(Sender<Job>),
    #[cfg(test)]
    Inline(Arc<Mutex<VecDeque<Job>>>),
}

impl Jobs {
    fn send(&self, job: Job) {
        match self {
            Jobs::Thread(tx) => {
                let _ = tx.send(job);
            }
            #[cfg(test)]
            Jobs::Inline(queue) => queue.lock().unwrap().push_back(job),
        }
    }
}

type ToneResult = (ToneRequest, Result<ToneAdvice, String>);

pub struct PedalPanel {
    sh: Arc<Mutex<Shared>>,
    jobs: Jobs,
    #[cfg(test)]
    worker: Option<Worker>,
    egui: egui::Context,
    tone_slot_path: PathBuf,
    backup_dir: PathBuf,
    view: view::ViewState,
    active: bool,
    last_tick: Instant,
    ticks: u32,
    advisor: ToneAdvisor,
    // the tones known, by request key; the advisor keeps them on disk too.
    tones: HashMap<String, ToneAdvice>,
    // the requests the advisor is answering: a tab switch lets them finish into `tones` rather than throwing the
    // work away.
    asking: HashMap<String, ToneRequest>,
    failed: HashMap<String, (ToneRequest, String)>,
    tone_results: (Sender<ToneResult>, Receiver<ToneResult>),
    closing: Arc<AtomicBool>,
    // 9D's level: while the flag is on, the pedal's USB sound is metered; playing on `back` measures the reference,
    // and playing on 9D moves 9D's AMP Volume until it plays as loud.
    meter: Option<LevelMeter>,
    open_meter: bool,
    meter_on: Arc<AtomicBool>,
    heard: Loudness,
    // what `heard` is measuring: the preset, and on 9D the tone in it. Any change starts over.
    heard_for: Option<(usize, Option<String>)>,
    settle: Instant,
    settle_time: Duration,
    asked_reference: bool,
    reference_saved: Option<Instant>,
    // the song a tab switch paused, from the window, and the request it belongs to: the tone's toast tells it.
    paused: Option<(String, f64)>,
    switch_note: Option<(String, String, f64)>,
    auto_seen: bool,
    toasts: Vec<Toast>,
}

/// What the top bar's pedal chip shows (§3): the preset sounding and its state.
#[derive(Clone, Debug, PartialEq)]
pub struct PedalChip {
    /// "1A", "9D", or "—" when disconnected.
    pub preset: String,
    pub state: ChipState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChipState {
    Saved,
    /// 9D with "tuning automático": "timbre da aba".
    Auto,
    Changed,
    Bypass,
    Disconnected,
}

/// The tone of a song tab, for the indicator before its title (§4.1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TabTone {
    /// Nothing to show: the tuning is off, the tone is ready, or the track gets none.
    Idle,
    /// The AI is making the tone: a spinner.
    Generating,
    /// It failed: a "!" whose hover says why and whose click tries again.
    Failed(String),
}

impl PedalPanel {
    pub fn new(egui: egui::Context, simulated: bool) -> PedalPanel {
        // the simulator keeps its flag and backups apart from the real pedal's, in the data dir of whoever runs it (a
        // throwaway HOME for snapshots), where they were in /tmp, shared by every run.
        let open_port: PortOpener = if simulated {
            let sim = SimulatedTankG::new(None);
            Arc::new(move || Some(Box::new(sim.clone()) as Box<dyn PedalPort>))
        } else {
            Arc::new(|| AlsaRawMidi::find_port().and_then(|p| AlsaRawMidi::open(&p).ok()).map(|m| Box::new(m) as Box<dyn PedalPort>))
        };
        let backup_dir = PedalPanel::data_dir(simulated);
        // the simulator's sound is not the pedal's USB sound: no level matching on it.
        PedalPanel::build(egui, open_port, backup_dir, ToneAdvisor::default(), !simulated, None)
    }

    // where the flag and the backups live: the simulator's apart from the real pedal's.
    fn data_dir(simulated: bool) -> PathBuf {
        crate::state::data_dir().join(if simulated { "tank-g-sim" } else { "tank-g" })
    }

    /// Whether "tuning automático" was left on, before the panel exists.
    pub fn auto_on_disk(simulated: bool) -> bool {
        ToneSlotState::load(&PedalPanel::data_dir(simulated).join("tone-slot.json")).auto
    }

    // `inline`: the jobs wait for `pump` instead of running on a thread (tests).
    fn build(
        egui: egui::Context,
        open_port: PortOpener,
        backup_dir: PathBuf,
        advisor: ToneAdvisor,
        open_meter: bool,
        #[allow(unused_variables)] inline: Option<()>,
    ) -> PedalPanel {
        let tone_slot_path = backup_dir.join("tone-slot.json");
        let tone_slot = ToneSlotState::load(&tone_slot_path);
        let auto = tone_slot.auto;
        let sh = Arc::new(Mutex::new(Shared::new(tone_slot)));
        let meter_on = Arc::new(AtomicBool::new(false));
        let worker = Worker {
            pedal: None,
            sh: sh.clone(),
            open_port,
            backup_dir: backup_dir.clone(),
            tone_slot_path: tone_slot_path.clone(),
            meter_on: meter_on.clone(),
        };
        #[cfg(test)]
        let (jobs, worker) = if inline.is_some() {
            (Jobs::Inline(Arc::new(Mutex::new(VecDeque::new()))), Some(worker))
        } else {
            (PedalPanel::spawn(worker, egui.clone()), None)
        };
        #[cfg(not(test))]
        let jobs = PedalPanel::spawn(worker, egui.clone());
        let mut panel = PedalPanel {
            sh,
            jobs,
            #[cfg(test)]
            worker,
            egui,
            tone_slot_path,
            backup_dir,
            view: view::ViewState::default(),
            active: false,
            last_tick: Instant::now(),
            ticks: 0,
            advisor,
            tones: HashMap::new(),
            asking: HashMap::new(),
            failed: HashMap::new(),
            tone_results: channel(),
            closing: Arc::new(AtomicBool::new(false)),
            meter: None,
            open_meter,
            meter_on,
            heard: Loudness::default(),
            heard_for: None,
            settle: Instant::now(),
            settle_time: Duration::from_millis(500),
            asked_reference: false,
            reference_saved: None,
            paused: None,
            switch_note: None,
            auto_seen: auto,
            toasts: vec![],
        };
        if auto {
            panel.start_meter();
        }
        panel
    }

    fn spawn(mut worker: Worker, wake: egui::Context) -> Jobs {
        let (jobs, rx) = channel::<Job>();
        std::thread::Builder::new()
            .name("pedal".into())
            .spawn(move || {
                for job in rx {
                    job(&mut worker);
                    worker.after_job();
                    worker.sh().queued -= 1;
                    wake.request_repaint();
                }
            })
            .expect("pedal thread");
        Jobs::Thread(jobs)
    }

    fn sh(&self) -> MutexGuard<'_, Shared> {
        self.sh.lock().unwrap()
    }

    fn send(&self, job: impl FnOnce(&mut Worker) + Send + 'static) {
        self.sh().queued += 1;
        self.jobs.send(Box::new(job));
    }

    fn run(&self, op: impl FnOnce(&mut Worker) -> PedalResult<()> + Send + 'static) {
        self.send(move |w| {
            w.run(op);
        });
    }

    // nothing to do but what the worker does after every job: give the tuning its chance.
    fn nudge(&self) {
        self.send(|_| {});
    }

    fn connect(&self, quiet: bool) {
        self.send(move |w| w.connect(quiet));
    }

    // the panel polls while it is on screen or the tuning is on, to know which preset plays.
    pub fn set_active(&mut self, active: bool) {
        self.active = active;
        if active && self.sh().connected.is_none() {
            self.connect(false);
        }
    }

    /// Called every frame, open or not: polling, the level meter, the worker's news and the advisor's answers.
    pub fn update(&mut self) {
        while let Ok((request, result)) = self.tone_results.1.try_recv() {
            self.tone_arrived(request, result);
        }
        // a preset chosen on the pedal may have turned the tuning on or off.
        let auto = self.sh().tone_slot.auto;
        if auto != self.auto_seen {
            self.auto_seen = auto;
            if auto {
                self.start_meter();
                self.fetch_tone();
            } else {
                self.stop_meter();
            }
        }
        let events: Vec<Event> = std::mem::take(&mut self.sh().events);
        for e in events {
            self.event_toast(e);
        }
        let blocks: Vec<f64> = self.meter.as_ref().map(|m| m.blocks.try_iter().collect()).unwrap_or_default();
        for rms in blocks {
            self.on_level(rms);
        }
        let watching = self.active || auto || self.meter.is_some();
        if watching && self.last_tick.elapsed() >= Duration::from_secs(1) {
            self.last_tick = Instant::now();
            self.ticks += 1;
            let (connected, queued) = {
                let sh = self.sh();
                (sh.connected.is_some(), sh.queued)
            };
            if !connected {
                // comes back by itself when the pedal is plugged in or returned from the VM.
                if self.ticks % 3 == 0 && queued == 0 {
                    self.connect(true);
                }
            } else if queued == 0 {
                self.send(Worker::poll);
            }
        }
        if watching || self.sh().queued > 0 || !self.asking.is_empty() {
            self.egui.request_repaint_after(Duration::from_millis(250));
        }
    }

    /// Whether the song plays (or counts in): a new tone goes to the pedal only while it is quiet (§4.1 step 5).
    pub fn set_audio_playing(&mut self, playing: bool) {
        let stopped = {
            let mut sh = self.sh();
            let stopped = sh.audio_playing && !playing;
            sh.audio_playing = playing;
            stopped
        };
        if stopped && self.sh().tone_slot.auto {
            self.nudge();
        }
    }

    /// Toasts the panel has for the window (§4.1 step 3), taken once.
    pub fn take_toasts(&mut self) -> Vec<Toast> {
        std::mem::take(&mut self.toasts)
    }

    /// B: bypass on or off.
    pub fn toggle_bypass(&mut self) {
        let (can, on) = {
            let sh = self.sh();
            (sh.can_edit(), !sh.bypassed)
        };
        if can {
            self.run(move |w| w.set_bypass(on));
        }
    }

    /// The top bar's chip (§3).
    pub fn chip(&self) -> PedalChip {
        let sh = self.sh();
        if sh.connected.is_none() {
            return PedalChip { preset: "—".into(), state: ChipState::Disconnected };
        }
        let preset = sh.sounding.map(preset::name).unwrap_or_else(|| "—".into());
        let state = if sh.bypassed {
            ChipState::Bypass
        } else if sh.auto_sounding() {
            ChipState::Auto
        } else if sh.dirty() {
            ChipState::Changed
        } else {
            ChipState::Saved
        };
        PedalChip { preset, state }
    }

    /// The indicator of the tab showing song `song_id` (§4.1).
    pub fn tone_state(&self, song_id: i64) -> TabTone {
        if !self.sh().tone_slot.auto {
            return TabTone::Idle;
        }
        if self.asking.values().any(|r| r.song_id == song_id) {
            return TabTone::Generating;
        }
        match self.failed.values().find(|(r, _)| r.song_id == song_id) {
            Some((_, why)) => TabTone::Failed(why.clone()),
            None => TabTone::Idle,
        }
    }

    /// A click on a tab's failed-tone "!": every tone that failed is asked again.
    pub fn retry_tone(&mut self) {
        let failed: Vec<ToneRequest> = self.failed.drain().map(|(_, (r, _))| r).collect();
        self.sh().tone_blocked = None;
        for r in failed {
            self.ask(r);
        }
        self.fetch_tone();
    }

    /// The toast's "Copiar para editar" (§4.1 step 3): the panel shows the "copy 9D to…" action, on a preset that is
    /// not 9D.
    pub fn start_copy_tone_slot(&mut self) {
        let sounding = self.sh().sounding;
        let keep = self.view.selected.filter(|&s| s != TONE_SLOT && Some(s) != sounding);
        self.view.selected = Some(keep.unwrap_or(TONE_SLOT - 1));
        self.view.picked = true;
        self.view.confirm = None;
        self.view.copy_focus = true;
    }

    /// The window's last tab switch, if it paused a song: its title and where (ms). Given before `set_song`.
    pub fn set_last_switch(&mut self, paused: Option<(String, f64)>) {
        self.paused = paused;
    }

    // ------------------------------------------------------------------ the active tab's tone

    /// The active tab's song or track changed. None (no song, or a track the pedal does not play) leaves the pedal as
    /// it is.
    pub fn set_song(&mut self, request: Option<ToneRequest>) {
        let paused = self.paused.take();
        if self.sh().active == request {
            return;
        }
        // whatever was being measured belongs to the tab before.
        self.heard.clear();
        self.heard_for = None;
        self.switch_note = request.as_ref().and_then(|r| paused.map(|(title, at)| (r.key(), title, at)));
        let auto = {
            let mut sh = self.sh();
            sh.active = request;
            sh.tone = None;
            sh.matching = None;
            sh.tone_blocked = None;
            sh.tone_slot.auto
        };
        if auto {
            self.fetch_tone();
        }
    }

    // the active tab's tone, known or kept on disk, goes to the worker paired with its request; else the advisor is
    // asked, once.
    fn fetch_tone(&mut self) {
        let Some(request) = self.sh().active.clone() else { return };
        if !self.offer_tone(&request) && !self.asking.contains_key(&request.key()) && !self.failed.contains_key(&request.key()) {
            self.ask(request);
        }
        // the pedal is reached even while the panel stays closed.
        if self.sh().connected.is_none() {
            self.connect(true);
        }
    }

    // true when the tone of `request` is known; it goes to the worker if `request` is the active one.
    fn offer_tone(&mut self, request: &ToneRequest) -> bool {
        let key = request.key();
        if !self.tones.contains_key(&key)
            && let Some(tone) = self.advisor.cached(request)
        {
            self.tones.insert(key.clone(), tone);
        }
        let Some(tone) = self.tones.get(&key).cloned() else { return false };
        let mut sh = self.sh();
        if sh.tone_slot.auto && sh.active.as_ref() == Some(request) {
            sh.tone = Some((request.clone(), tone));
            sh.tone_blocked = None;
            drop(sh);
            self.nudge();
        }
        true
    }

    fn ask(&mut self, request: ToneRequest) {
        if self.asking.insert(request.key(), request.clone()).is_some() {
            return;
        }
        let (advisor, tx, wake, closing) = (self.advisor.clone(), self.tone_results.0.clone(), self.egui.clone(), self.closing.clone());
        std::thread::spawn(move || {
            let result = advisor.ask(&request, &move || closing.load(Ordering::Relaxed));
            let _ = tx.send((request, result));
            wake.request_repaint();
        });
    }

    // an answer, for whichever tab: kept, and offered to the worker only if its tab is the active one.
    fn tone_arrived(&mut self, request: ToneRequest, result: Result<ToneAdvice, String>) {
        let key = request.key();
        self.asking.remove(&key);
        match result {
            Ok(tone) => {
                self.failed.remove(&key);
                self.tones.insert(key.clone(), tone);
                // offered to the tab in front when it shares the key (same song and track name), not only to the
                // exact request that asked.
                let active = self.sh().active.clone();
                if let Some(active) = active.filter(|a| a.key() == key) {
                    self.offer_tone(&active);
                }
            }
            Err(why) => {
                if self.sh().active.as_ref() == Some(&request) {
                    self.push_toast(ToastKind::Warn, format!("Sem timbre para {}", request.title), why.clone(), None);
                }
                self.failed.insert(key, (request, why));
            }
        }
    }

    fn set_tone_slot(&mut self, on: bool) {
        {
            let mut sh = self.sh();
            sh.tone_slot.auto = on;
            sh.tone_slot.save(&self.tone_slot_path);
            sh.tone_blocked = None;
            if !on {
                sh.matching = None;
            }
        }
        self.auto_seen = on;
        if on {
            self.start_meter();
            self.fetch_tone();
            if self.sh().connected.is_none() {
                self.connect(false);
            }
            return;
        }
        self.stop_meter();
        self.run(Worker::tone_off);
    }

    // a double click in the grid, or "Trocar para 2C": 9D turns the tuning on (§7.1), any other preset turns it off.
    fn choose(&mut self, slot: usize) {
        if slot != TONE_SLOT {
            // off at once, here: a job still queued checks the flag when it runs, and finds it off. Not back to the
            // preset from before: the one chosen is loaded.
            if self.sh().tone_slot.auto {
                let mut sh = self.sh();
                sh.tone_slot.auto = false;
                sh.matching = None;
                sh.tone_slot.save(&self.tone_slot_path);
                drop(sh);
                self.auto_seen = false;
                self.stop_meter();
            }
            self.run(move |w| w.load(slot));
            return;
        }
        self.set_tone_slot(true);
        // with no tone to write (no song, a drum track) or in bypass, 9D is loaded as it is; a tone still being made
        // leaves the pedal where it is until it is ready (§4.1 step 2).
        let (none, bypassed) = {
            let sh = self.sh();
            (sh.active.is_none(), sh.bypassed)
        };
        if none || bypassed {
            self.run(|w| w.load(TONE_SLOT));
        }
    }

    // ------------------------------------------------------------------ toasts

    fn push_toast(&mut self, kind: ToastKind, title: String, detail: String, action: Option<(String, ToastAction)>) {
        self.toasts.retain(|t| t.title != title);
        self.toasts.push(Toast { kind, title, detail, action, at: Instant::now() });
    }

    fn event_toast(&mut self, e: Event) {
        match e {
            Event::ToneIn { request, volume_known } => {
                let mut detail = vec![];
                if let Some((key, title, at)) = self.switch_note.take() {
                    if key == request.key() {
                        detail.push(format!("{title} pausada em {}", crate::music::format_time(at)));
                    } else {
                        self.switch_note = Some((key, title, at));
                    }
                }
                if volume_known {
                    detail.push("volume igualado".into());
                } else if self.meter_on.load(Ordering::Relaxed) {
                    detail.push("o volume se iguala enquanto você toca".into());
                }
                let action = Some(("Copiar para editar".into(), ToastAction::CopyToneSlot));
                self.push_toast(ToastKind::Success, format!("Timbre de {} no 9D", request.title), detail.join(" · "), action);
            }
            Event::Info(title, detail) => self.push_toast(ToastKind::Info, title, detail, None),
            Event::Done(title, detail) => self.push_toast(ToastKind::Success, title, detail, None),
            Event::Failed(title, detail) => self.push_toast(ToastKind::Warn, title, detail, None),
        }
    }

    // ------------------------------------------------------------------ 9D's level

    fn back_name(&self) -> String {
        self.sh().tone_slot.back.map(preset::name).unwrap_or_else(|| "preset de antes".into())
    }

    fn start_meter(&mut self) {
        if self.meter_on.load(Ordering::Relaxed) || !self.sh().tone_slot.auto {
            return;
        }
        if !self.open_meter {
            return;
        }
        let wake = self.egui.clone();
        match LevelMeter::open_pedal(move || wake.request_repaint()) {
            Ok(Some(meter)) => {
                self.meter = Some(meter);
                self.meter_on.store(true, Ordering::Relaxed);
            }
            Ok(None) => {}
            Err(e) => self.push_toast(ToastKind::Warn, "Sem medir o volume do pedal".into(), e, None),
        }
    }

    fn stop_meter(&mut self) {
        self.meter = None;
        self.meter_on.store(false, Ordering::Relaxed);
        self.heard.clear();
        self.heard_for = None;
        self.sh().matching = None;
    }

    // one block of what the pedal plays, counted for the preset sounding (and on 9D for the tone in it); a change of
    // preset, of tone or of volume starts over.
    fn on_level(&mut self, rms: f64) {
        let (slot, key, back, ok) = {
            let sh = self.sh();
            let ok = sh.connected.is_some() && !sh.busy && !sh.sending && !sh.bypassed && sh.queued == 0;
            (sh.sounding, sh.in_9d.as_ref().map(ToneRequest::key), sh.tone_slot.back, ok)
        };
        let Some(slot) = slot.filter(|_| ok && self.meter_on.load(Ordering::Relaxed)) else {
            self.heard_for = None;
            return;
        };
        let key = if slot == TONE_SLOT { key } else { None };
        if self.heard_for.as_ref() != Some(&(slot, key.clone())) {
            self.heard_for = Some((slot, key.clone()));
            self.heard.clear();
            self.settle = Instant::now() + self.settle_time;
        }
        if Instant::now() < self.settle {
            return;
        }
        self.heard.push(rms);
        let Some(level) = self.heard.level() else { return };
        if Some(slot) == back {
            // the player's own preset, the level 9D should match; saved now and then, not on every block.
            let recent = self.reference_saved.is_some_and(|t| t.elapsed() < Duration::from_secs(10));
            let mut sh = self.sh();
            if sh.tone_slot.reference.is_some_and(|known| (known - level).abs() < 0.5 || recent) {
                return;
            }
            sh.tone_slot.reference = Some(level);
            sh.tone_slot.save(&self.tone_slot_path);
            drop(sh);
            self.reference_saved = Some(Instant::now());
        } else if slot == TONE_SLOT {
            let (matching, live, reference) = {
                let sh = self.sh();
                (sh.matching.clone(), sh.live.clone(), sh.tone_slot.reference)
            };
            let Some(key) = key.filter(|k| matching.as_ref() == Some(k)) else { return };
            let Some(live) = live else { return };
            let Some(reference) = reference else {
                if !self.asked_reference {
                    let text = format!("Toque um pouco no {} para o 9D aprender o volume.", self.back_name());
                    self.sh().note = text;
                }
                self.asked_reference = true;
                return;
            };
            let volume = preset::volume().shown(&live);
            let off = level - reference;
            let next = if off.abs() <= loudness::TOLERANCE { volume } else { next_volume(volume, off) };
            let back = self.back_name();
            // the step carries the key of the tone it measured: a tab switched meanwhile makes it a no-op.
            if next == volume {
                self.run(move |w| w.keep_tone_volume(key, back));
            } else {
                self.run(move |w| w.set_tone_volume(key, next, off, back));
            }
            self.heard.clear();
        }
    }

    // ------------------------------------------------------------------ edits from the panel

    fn switch(&self, block: &'static Block, on: bool) {
        let mut sh = self.sh();
        if sh.live.is_none() || !sh.can_edit_preset() {
            return;
        }
        if let Some(offset) = block.switch_offset {
            sh.live.as_mut().unwrap()[offset] = on as u8;
            sh.last_edit = Instant::now();
            drop(sh);
            self.send(move |w| w.set_switch(offset, on));
            return;
        }
        // GATE and CAB are off at 0 and come back with the value they had.
        let offset = block.controls[0].offset;
        let value = if on {
            sh.remembered.get(&offset).copied().or(on_default(offset)).unwrap_or(1)
        } else {
            let current = sh.live.as_ref().unwrap()[offset];
            if current != 0 {
                sh.remembered.insert(offset, current);
            }
            0
        };
        sh.live.as_mut().unwrap()[offset] = value;
        drop(sh);
        self.queue_knobs();
    }

    fn set_control(&self, control: &'static Control, shown: i32) {
        let mut sh = self.sh();
        if sh.live.is_none() || !sh.can_edit_preset() {
            return;
        }
        let stored = control.stored(shown);
        if sh.live.as_ref().unwrap()[control.offset] == stored {
            return;
        }
        sh.live.as_mut().unwrap()[control.offset] = stored;
        if on_default(control.offset).is_some() {
            sh.remembered.insert(control.offset, stored);
        }
        drop(sh);
        self.queue_knobs();
    }

    fn queue_knobs(&self) {
        let mut sh = self.sh();
        sh.last_edit = Instant::now();
        let start = !sh.knobs_pending && !sh.sending;
        sh.knobs_pending = true;
        drop(sh);
        if start {
            self.send(Worker::send_knobs);
        }
    }

    // "Descartar mudanças": the preset loaded again, as stored.
    fn discard(&self) {
        let sounding = self.sh().sounding;
        if let Some(slot) = sounding {
            self.run(move |w| w.load(slot));
        }
    }

    fn save_to(&self, slot: usize) {
        let from = self.sh().sounding;
        self.run(move |w| {
            w.save_live_to(slot)?;
            let what = match from {
                Some(f) if f != slot => format!("{} salvo em {}", preset::name(f), preset::name(slot)),
                _ => format!("{} salvo", preset::name(slot)),
            };
            w.sh().done(what, "");
            Ok(())
        });
    }

    fn copy_tone_slot(&self, target: usize) {
        self.run(move |w| w.copy_tone_slot(target));
    }

    fn backup(&self) {
        let dir = self.backup_dir.clone();
        let (jobs, sh) = (self.jobs.clone(), self.sh.clone());
        std::thread::spawn(move || {
            let _ = std::fs::create_dir_all(&dir);
            let Some(path) = rfd::FileDialog::new()
                .set_title("Backup dos presets da Tank-G")
                .set_directory(&dir)
                .set_file_name(format!("tank-g-presets-{}.bin", crate::pedal::selftest::stamp()))
                .save_file()
            else {
                return;
            };
            sh.lock().unwrap().queued += 1;
            jobs.send(Box::new(move |w: &mut Worker| {
                w.run(move |w| {
                    let table = w.pedal()?.read_table()?;
                    std::fs::write(&path, &table).map_err(|e| PedalError::Refused(e.to_string()))?;
                    let mut sh = w.sh();
                    sh.table = Some(table);
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    sh.done("36 presets exportados", name);
                    Ok(())
                });
            }));
        });
    }

    // the file is picked on a thread; what differs from the pedal (9D left out) waits for the inline confirmation.
    fn pick_restore(&self) {
        let dir = self.backup_dir.clone();
        let sh = self.sh.clone();
        let wake = self.egui.clone();
        std::thread::spawn(move || {
            let Some(path) = rfd::FileDialog::new()
                .set_title("Restaurar presets da Tank-G")
                .set_directory(&dir)
                .add_filter("Backup da Tank-G", &["bin"])
                .pick_file()
            else {
                return;
            };
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let backup = std::fs::read(&path).unwrap_or_default();
            let mut s = sh.lock().unwrap();
            if backup.len() != tankg::TABLE_SIZE || backup[0] != 0xA5 || backup[1] != 0x5A {
                s.failed(format!("{name} não é um backup da Tank-G"), format!("{} bytes começando com A5 5A", tankg::TABLE_SIZE));
                wake.request_repaint();
                return;
            }
            let Some(table) = s.table.clone() else { return };
            let slots: Vec<usize> =
                (0..PRESET_COUNT).filter(|&p| p != TONE_SLOT && from_table(&backup, p) != from_table(&table, p)).collect();
            if slots.is_empty() {
                s.done(format!("{name} é igual ao que está na pedaleira"), "");
            } else {
                s.restore = Some(RestoreOffer { name, backup, slots });
            }
            wake.request_repaint();
        });
    }

    fn restore(&self) {
        let Some(offer) = self.sh().restore.take() else { return };
        self.run(move |w| w.restore(offer.backup, offer.slots));
    }
}

impl Drop for PedalPanel {
    // an advisor still asking is stopped with the app.
    fn drop(&mut self) {
        self.closing.store(true, Ordering::Relaxed);
    }
}

fn is_on(block: &Block, p: &Preset) -> bool {
    match block.switch_offset {
        Some(offset) => p[offset] != 0,
        None => p[block.controls[0].offset] != 0,
    }
}
