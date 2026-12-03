//! The Tank-G panel: the sounding preset with its six blocks, edited live, and the preset operations of the vendor
//! editor (save, save to, swap, bypass, backup and restore), and "tuning automático".
//!
//! The pedal answers one request at a time and a request may wait a second for its reply, so a worker thread owns
//! the pedal and runs the panel's operations in order; the panel and the worker share what the panel shows. The
//! pedal sends nothing on its own, so while the panel is open it polls once a second: the active preset register for
//! footswitch changes and bypass, and the live block for knobs turned in LIVE mode.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Color32, Layout, RichText, Stroke, Ui, vec2};

use super::theme::{self, BRASS, COPPER, FAINT, INK, ROW, RUST, SUBTLE, bold, mono};
use crate::audio::input::LevelMeter;
use crate::pedal::loudness::{self, Loudness, next_volume};
use crate::pedal::preset::{self, BLOCKS, Block, Control, Preset};
use crate::pedal::rawmidi::{AlsaRawMidi, PedalPort};
use crate::pedal::sim::SimulatedTankG;
use crate::pedal::tankg::{self, PRESET_COUNT, PedalError, PedalResult, TankG, decode_register, from_table};
use crate::pedal::tone::{ToneAdvice, ToneAdvisor, ToneRequest, ToneSlotState};

pub const WIDTH: f32 = 352.0;
// "tuning automático" keeps each song's tone in 9D.
const TONE_SLOT: usize = PRESET_COUNT - 1;
// the threshold and IR a block gets when switched on without a remembered value.
fn on_default(offset: usize) -> Option<u8> {
    match offset {
        4 => Some(30),
        17 => Some(1),
        _ => None,
    }
}

type Job = Box<dyn FnOnce(&mut Worker) + Send>;

/// What the panel shows and the worker keeps up to date.
pub struct Shared {
    pub connected: Option<(String, String)>,
    pub connecting: bool,
    pub table: Option<Vec<u8>>,
    pub live: Option<Preset>,
    pub register: Option<Vec<u8>>,
    pub sounding: Option<usize>,
    pub bypassed: bool,
    pub bank: usize,
    pub busy: bool,
    pub sending: bool,
    pub knobs_pending: bool,
    pub last_edit: Instant,
    backed_up: bool,
    pub status: (String, bool),
    pub confirm: Option<(String, Job)>,
    pub tone_slot: ToneSlotState,
    tone_slot_pending: bool,
    pub tone: Option<ToneAdvice>,
    pub tone_request: Option<ToneRequest>,
    pub matching: bool,
    remembered: HashMap<usize, u8>,
    queued: usize,
}

impl Shared {
    fn status(&mut self, text: impl Into<String>, error: bool) {
        self.status = (text.into(), error);
    }

    fn dirty(&self) -> bool {
        match (&self.table, &self.live, self.sounding) {
            (Some(t), Some(live), Some(s)) => from_table(t, s) != *live,
            _ => false,
        }
    }

    fn can_edit(&self) -> bool {
        self.connected.is_some() && !self.busy && self.sounding.is_some()
    }

    // in bypass only Bypass and the preset buttons work: the pedal reads the live block as zeros.
    fn can_edit_preset(&self) -> bool {
        self.can_edit() && !self.bypassed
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
    open_port: Arc<dyn Fn() -> Option<Box<dyn PedalPort>> + Send + Sync>,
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
                    self.sh().status("Tank-G não encontrada. Se ela está passada para a VM win11, devolva-a ao Linux.", true);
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
            if let Some(s) = pedal.sounding {
                sh.bank = s / 4 + 1;
            }
            sh.status("conectada", false);
            drop(sh);
            self.pedal = Some(pedal);
            Ok(())
        })();
        if let Err(e) = result {
            self.disconnect();
            if !quiet {
                self.sh().status(format!("não conectou: {e}"), true);
            }
        }
        self.sh().connecting = false;
        self.sync_tone_slot();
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
        sh.confirm = None;
    }

    fn lost(&mut self, e: &PedalError) {
        if let PedalError::Lost(why) = e {
            self.disconnect();
            self.sh().status(format!("perdeu a pedaleira: {why}"), true);
        } else {
            self.sh().status(e.to_string(), true);
        }
    }

    fn quiet_since_edit(&self) -> bool {
        let sh = self.sh();
        !sh.busy && !sh.sending && sh.last_edit.elapsed() >= Duration::from_millis(1500)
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
                drop(sh);
                let pedal = self.pedal()?;
                pedal.bypassed = bypassed;
                pedal.sounding = sounding;
                sh = self.sh();
                sh.sounding = sounding;
                if let Some(s) = sounding {
                    sh.bank = s / 4 + 1;
                }
            }
            if let Some(l) = live {
                sh.live = Some(l);
            }
            Ok(())
        })();
        if let Err(e) = result {
            self.lost(&e);
        }
    }

    // one pedal operation with the panel locked; a lost pedal disconnects.
    fn run(&mut self, op: impl FnOnce(&mut Worker) -> PedalResult<()>) {
        if self.pedal.is_none() || self.sh().busy {
            return;
        }
        self.sh().busy = true;
        let result = op(self);
        self.mirror();
        if let Err(e) = result {
            self.lost(&e);
        }
        self.sh().busy = false;
        // a tone that arrived while the panel was busy goes to 9D now.
        self.sync_tone_slot();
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
        sh.bank = slot / 4 + 1;
        sh.status(format!("{} carregado", preset::name(slot)), false);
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
        sh.status(if on { "bypass ligado" } else { "bypass desligado" }, false);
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
        let sounding = pedal.sounding;
        let mut sh = self.sh();
        sh.table = Some(table);
        sh.live = Some(live);
        sh.register = Some(register);
        sh.bypassed = false;
        if let Some(s) = sounding {
            sh.bank = s / 4 + 1;
        }
        Ok(())
    }

    fn save_live_to(&mut self, slot: usize) -> PedalResult<()> {
        let live = self.sh().live.clone().ok_or_else(|| PedalError::Refused("nada para gravar".into()))?;
        self.backup_once()?;
        self.pedal()?.save(slot, &live)?;
        self.after_store()
    }

    fn swap(&mut self, a: usize, b: usize) -> PedalResult<()> {
        self.backup_once()?;
        let pedal = self.pedal()?;
        let first = pedal.read_slot(a)?;
        let second = pedal.read_slot(b)?;
        pedal.store(b, &first)?;
        pedal.store(a, &second)?;
        pedal.commit()?;
        // the sound that was playing now lives in the other slot; follow it, as the editor does.
        pedal.load(b)?;
        self.after_store()?;
        self.sh().status(format!("{} e {} trocados", preset::name(a), preset::name(b)), false);
        Ok(())
    }

    fn restore(&mut self, backup: Vec<u8>, slots: Vec<usize>) -> PedalResult<()> {
        self.backup_once()?;
        for (i, &s) in slots.iter().enumerate() {
            self.sh().status(format!("restaurando {}/{}…", i + 1, slots.len()), false);
            self.pedal()?.store(s, &from_table(&backup, s))?;
        }
        let pedal = self.pedal()?;
        pedal.commit()?;
        // the sounding preset may have changed under it.
        if let Some(s) = pedal.sounding {
            pedal.load(s)?;
        }
        self.after_store()?;
        self.sh().status(format!("{} presets restaurados", slots.len()), false);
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
            let Some(live) = live else { continue };
            if let Err(e) = self.pedal.as_mut().unwrap().write_knobs(&live) {
                self.sh().sending = false;
                self.lost(&e);
                return;
            }
        }
    }

    fn set_switch(&mut self, offset: usize, on: bool) {
        let result = self.pedal().and_then(|p| p.set_switch(offset, on));
        self.sh().last_edit = Instant::now();
        if let Err(e) = result {
            self.lost(&e);
        }
    }

    // ------------------------------------------------------------------ suggested tone

    fn sync_tone_slot(&mut self) {
        {
            let sh = self.sh();
            if !sh.tone_slot_pending || !sh.tone_slot.auto || sh.tone.is_none() || sh.table.is_none() || sh.busy || self.pedal.is_none() {
                return;
            }
        }
        self.sh().tone_slot_pending = false;
        self.run(Worker::tone_to_slot);
    }

    // stores the tone in 9D over 9D's own bytes 18–20, then loads 9D.
    fn tone_to_slot(&mut self) -> PedalResult<()> {
        let (tone, request, table) = {
            let sh = self.sh();
            (sh.tone.clone(), sh.tone_request.clone(), sh.table.clone())
        };
        let (Some(tone), Some(table)) = (tone, table) else { return Ok(()) };
        let sounding = self.pedal()?.sounding;
        let bypassed = self.pedal()?.bypassed;
        {
            let mut sh = self.sh();
            if let Some(s) = sounding
                && s != TONE_SLOT
                && sh.tone_slot.back != Some(s)
            {
                sh.tone_slot.back = Some(s);
                sh.tone_slot.reference = None;
                sh.tone_slot.save(&self.tone_slot_path);
            }
        }
        let stored = from_table(&table, TONE_SLOT);
        let mut target = tone.apply_to(&stored);
        let volume = preset::volume();
        // the volume the song matched at before, else 6 dB under Claude's: the matching raises it as the player plays,
        // rather than 9D starting loud.
        let known = request.as_ref().and_then(|r| self.sh().tone_slot.volumes.as_ref()?.get(&r.key()).copied()).filter(|v| *v > 0);
        if let Some(v) = known {
            target[volume.offset] = volume.stored(v);
        } else if self.meter_on.load(Ordering::Relaxed) {
            target[volume.offset] = volume.stored(next_volume(volume.shown(&target), 6.0));
        }
        self.sh().matching = true;
        if stored != target {
            self.backup_once()?;
            self.pedal()?.save(TONE_SLOT, &target)?;
        } else if sounding != Some(TONE_SLOT) || bypassed {
            self.pedal()?.load(TONE_SLOT)?;
        } else {
            return Ok(());
        }
        self.after_store()?;
        let song = request.map(|r| r.title).unwrap_or_default();
        self.sh().status(format!("{}: tom de {song}", preset::name(TONE_SLOT)), false);
        Ok(())
    }

    // one step of the matching, on the live block, and only while 9D still sounds.
    fn set_tone_volume(&mut self, volume: i32, off: f64, back: String) -> PedalResult<()> {
        let pedal = self.pedal()?;
        if decode_register(&pedal.read_register()?).and_then(|r| r.slot) != Some(TONE_SLOT) {
            return Ok(());
        }
        let Some(mut live) = self.sh().live.clone() else { return Ok(()) };
        live[preset::volume().offset] = preset::volume().stored(volume);
        self.pedal()?.write_knobs(&live)?;
        let mut sh = self.sh();
        sh.live = Some(live);
        sh.status(format!("{} {off:+.1} dB do {back}: volume {volume}", preset::name(TONE_SLOT)), false);
        Ok(())
    }

    // matched (or the knob is at its end): 9D keeps the volume, stored in 9D and remembered for the song.
    fn keep_tone_volume(&mut self, back: String) -> PedalResult<()> {
        let vol = preset::volume();
        let (live, table, request) = {
            let mut sh = self.sh();
            sh.matching = false;
            (sh.live.clone(), sh.table.clone(), sh.tone_request.clone())
        };
        let (Some(live), Some(table)) = (live, table) else { return Ok(()) };
        let volume = vol.shown(&live);
        if let Some(r) = request {
            let mut sh = self.sh();
            sh.tone_slot.volumes.get_or_insert_default().insert(r.key(), volume);
            sh.tone_slot.save(&self.tone_slot_path);
        }
        let stored = from_table(&table, TONE_SLOT);
        if stored[vol.offset] != live[vol.offset]
            && decode_register(&self.pedal()?.read_register()?).and_then(|r| r.slot) == Some(TONE_SLOT)
        {
            let mut target = stored.clone();
            target[vol.offset] = live[vol.offset];
            self.backup_once()?;
            self.pedal()?.save(TONE_SLOT, &target)?;
            self.after_store()?;
        }
        self.sh().status(format!("{}: volume {volume}, no nível do {back}", preset::name(TONE_SLOT)), false);
        Ok(())
    }
}

pub struct PedalPanel {
    sh: Arc<Mutex<Shared>>,
    jobs: Sender<Job>,
    egui: egui::Context,
    tone_slot_path: PathBuf,
    backup_dir: PathBuf,
    target: usize,
    active: bool,
    last_tick: Instant,
    ticks: u32,
    advisor: ToneAdvisor,
    tone_cancel: Option<Arc<AtomicBool>>,
    tone_results: (Sender<(Arc<AtomicBool>, Result<ToneAdvice, String>)>, Receiver<(Arc<AtomicBool>, Result<ToneAdvice, String>)>),
    // 9D's level: while the flag is on, the pedal's USB sound is metered; playing on `back` measures the reference,
    // and playing on 9D moves 9D's AMP Volume until it plays as loud.
    meter: Option<LevelMeter>,
    meter_on: Arc<AtomicBool>,
    heard: Loudness,
    heard_slot: Option<usize>,
    settle: Instant,
    asked_reference: bool,
    reference_saved: Option<Instant>,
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

impl super::App {
    /// The pedal panel on the right (§7), pushing the middle aside.
    pub(super) fn pedal_side(&mut self, ui: &mut Ui) {
        let body = ui.max_rect().shrink2(vec2(16.0, 18.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
            if let Some(panel) = &mut self.pedal {
                panel.ui(ui);
            }
        });
    }
}

impl PedalPanel {
    pub fn new(egui: egui::Context, simulated: bool) -> PedalPanel {
        let (open_port, backup_dir): (Arc<dyn Fn() -> Option<Box<dyn PedalPort>> + Send + Sync>, PathBuf) = if simulated {
            let sim = SimulatedTankG::new(None);
            (Arc::new(move || Some(Box::new(sim.clone()) as Box<dyn PedalPort>)), std::env::temp_dir().join("tabjam-pedal-sim"))
        } else {
            (
                Arc::new(|| AlsaRawMidi::find_port().and_then(|p| AlsaRawMidi::open(&p).ok()).map(|m| Box::new(m) as Box<dyn PedalPort>)),
                crate::state::data_dir().join("tank-g"),
            )
        };
        let tone_slot_path = backup_dir.join("tone-slot.json");
        let sh = Arc::new(Mutex::new(Shared {
            connected: None,
            connecting: false,
            table: None,
            live: None,
            register: None,
            sounding: None,
            bypassed: false,
            bank: 1,
            busy: false,
            sending: false,
            knobs_pending: false,
            last_edit: Instant::now() - Duration::from_secs(10),
            backed_up: false,
            status: (String::new(), false),
            confirm: None,
            tone_slot: ToneSlotState::load(&tone_slot_path),
            tone_slot_pending: false,
            tone: None,
            tone_request: None,
            matching: false,
            remembered: HashMap::new(),
            queued: 0,
        }));
        let (jobs, rx) = channel::<Job>();
        let meter_on = Arc::new(AtomicBool::new(false));
        let mut worker = Worker {
            pedal: None,
            sh: sh.clone(),
            open_port,
            backup_dir: backup_dir.clone(),
            tone_slot_path: tone_slot_path.clone(),
            meter_on: meter_on.clone(),
        };
        let wake = egui.clone();
        std::thread::Builder::new()
            .name("pedal".into())
            .spawn(move || {
                for job in rx {
                    job(&mut worker);
                    worker.mirror();
                    worker.sh().queued -= 1;
                    wake.request_repaint();
                }
            })
            .expect("pedal thread");
        let mut panel = PedalPanel {
            sh,
            jobs,
            egui,
            tone_slot_path,
            backup_dir,
            target: 1,
            active: false,
            last_tick: Instant::now(),
            ticks: 0,
            advisor: ToneAdvisor::default(),
            tone_cancel: None,
            tone_results: channel(),
            meter: None,
            meter_on,
            heard: Loudness::default(),
            heard_slot: None,
            settle: Instant::now(),
            asked_reference: false,
            reference_saved: None,
        };
        if panel.sh().tone_slot.auto {
            panel.start_meter();
        }
        panel
    }

    fn sh(&self) -> MutexGuard<'_, Shared> {
        self.sh.lock().unwrap()
    }

    fn send(&self, job: impl FnOnce(&mut Worker) + Send + 'static) {
        self.sh().queued += 1;
        let _ = self.jobs.send(Box::new(job));
    }

    fn run(&self, op: impl FnOnce(&mut Worker) -> PedalResult<()> + Send + 'static) {
        self.send(move |w| w.run(op));
    }

    fn connect(&self, quiet: bool) {
        self.send(move |w| w.connect(quiet));
    }

    // the panel polls only while it is on screen; the level matching keeps polling, to know which preset plays.
    pub fn set_active(&mut self, active: bool) {
        self.active = active;
        if active && self.sh().connected.is_none() {
            self.connect(false);
        }
    }

    /// Called every frame, open or not: polling, the level meter and Claude's answers.
    pub fn update(&mut self) {
        while let Ok((cancel, result)) = self.tone_results.1.try_recv() {
            if cancel.load(Ordering::Relaxed) {
                continue;
            }
            if self.tone_cancel.as_ref().is_some_and(|c| Arc::ptr_eq(c, &cancel)) {
                self.tone_cancel = None;
            }
            match result {
                Ok(advice) => {
                    let mut sh = self.sh();
                    sh.tone = Some(advice);
                    sh.status("", false);
                    drop(sh);
                    self.queue_tone_slot();
                }
                Err(e) => self.sh().status(format!("sem tom do Claude: {e}"), true),
            }
        }
        let blocks: Vec<f64> = self.meter.as_ref().map(|m| m.blocks.try_iter().collect()).unwrap_or_default();
        for rms in blocks {
            self.on_level(rms);
        }
        if (self.active || self.meter.is_some()) && self.last_tick.elapsed() >= Duration::from_secs(1) {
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
        if self.active || self.meter.is_some() || self.sh().queued > 0 {
            self.egui.request_repaint_after(Duration::from_millis(250));
        }
    }

    /// Whether the song plays (or counts in): a new tone goes to the pedal only while it is quiet (§4.1 step 5).
    pub fn set_audio_playing(&mut self, _playing: bool) {}

    /// Toasts the panel has for the window (§4.1 step 3), taken once.
    pub fn take_toasts(&mut self) -> Vec<super::Toast> {
        vec![]
    }

    /// B: bypass on or off.
    pub fn toggle_bypass(&mut self) {}

    /// The top bar's chip (§3).
    pub fn chip(&self) -> PedalChip {
        PedalChip { preset: "—".into(), state: ChipState::Disconnected }
    }

    /// The indicator of the tab showing song `song_id` (§4.1).
    pub fn tone_state(&self, _song_id: i64) -> TabTone {
        TabTone::Idle
    }

    /// A click on a tab's failed-tone "!": ask again.
    pub fn retry_tone(&mut self) {}

    /// The toast's "Copiar para editar" (§4.1 step 3): the panel shows the "copy 9D to…" action.
    pub fn start_copy_tone_slot(&mut self) {}

    // ------------------------------------------------------------------ suggested tone

    /// The open song or track changed. None (no song, or a track the pedal does not play) leaves the pedal as it is.
    pub fn set_song(&mut self, request: Option<ToneRequest>) {
        if self.sh().tone_request == request {
            return;
        }
        if let Some(c) = self.tone_cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        let auto = {
            let mut sh = self.sh();
            sh.tone_request = request;
            sh.tone = None;
            sh.tone_slot.auto
        };
        if auto {
            self.fetch_tone();
        }
    }

    // the tone saved for the song, else Claude's answer; either goes to 9D.
    fn fetch_tone(&mut self) {
        let Some(request) = self.sh().tone_request.clone() else { return };
        if self.sh().tone.is_some() || self.tone_cancel.is_some() {
            return;
        }
        match self.advisor.cached(&request) {
            Some(tone) => {
                self.sh().tone = Some(tone);
                self.queue_tone_slot();
            }
            None => {
                let cancel = Arc::new(AtomicBool::new(false));
                self.tone_cancel = Some(cancel.clone());
                self.sh().status(format!("perguntando ao Claude o tom de {}…", request.title), false);
                let (advisor, tx, wake) = (self.advisor.clone(), self.tone_results.0.clone(), self.egui.clone());
                std::thread::spawn(move || {
                    let c = cancel.clone();
                    let result = advisor.ask(&request, &move || c.load(Ordering::Relaxed));
                    let _ = tx.send((cancel, result));
                    wake.request_repaint();
                });
            }
        }
        // the pedal is reached even while the drawer stays closed.
        if self.sh().connected.is_none() {
            self.connect(true);
        }
    }

    // only on events (flag on, a new tone, a connection): a footswitch move away from 9D is kept until the next song.
    fn queue_tone_slot(&self) {
        let mut sh = self.sh();
        if !sh.tone_slot.auto {
            return;
        }
        sh.tone_slot_pending = true;
        drop(sh);
        self.send(Worker::sync_tone_slot);
    }

    fn set_tone_slot(&mut self, on: bool) {
        let path = self.tone_slot_path.clone();
        {
            let mut sh = self.sh();
            sh.tone_slot.auto = on;
            sh.tone_slot.save(&path);
        }
        if on {
            self.start_meter();
            if self.sh().tone.is_some() {
                self.queue_tone_slot();
            } else {
                self.fetch_tone();
            }
            if self.sh().connected.is_none() {
                self.connect(false);
            }
            return;
        }
        self.sh().tone_slot_pending = false;
        self.stop_meter();
        // off: back to the preset that sounded before 9D took over, if 9D is still the one sounding.
        let (back, sounding) = {
            let sh = self.sh();
            (sh.tone_slot.back, sh.sounding)
        };
        if let Some(back) = back
            && sounding == Some(TONE_SLOT)
        {
            self.run(move |w| w.load(back));
        }
    }

    // ------------------------------------------------------------------ 9D's level

    fn back_name(&self) -> String {
        self.sh().tone_slot.back.map(preset::name).unwrap_or_else(|| "preset de antes".into())
    }

    fn start_meter(&mut self) {
        if self.meter.is_some() || !self.sh().tone_slot.auto {
            return;
        }
        let wake = self.egui.clone();
        match LevelMeter::open_pedal(move || wake.request_repaint()) {
            Ok(Some(meter)) => {
                self.meter = Some(meter);
                self.meter_on.store(true, Ordering::Relaxed);
            }
            Ok(None) => {}
            Err(e) => self.sh().status(format!("sem medir o volume: {e}"), true),
        }
    }

    fn stop_meter(&mut self) {
        self.meter = None;
        self.meter_on.store(false, Ordering::Relaxed);
        self.heard.clear();
        self.heard_slot = None;
        self.sh().matching = false;
    }

    // one block of what the pedal plays, counted for the preset sounding; a change of preset or volume starts over.
    fn on_level(&mut self, rms: f64) {
        let (slot, ok) = {
            let sh = self.sh();
            (sh.sounding, sh.connected.is_some() && !sh.busy && !sh.sending && !sh.bypassed && sh.queued == 0)
        };
        let Some(slot) = slot.filter(|_| ok && self.meter.is_some()) else {
            self.heard_slot = None;
            return;
        };
        if Some(slot) != self.heard_slot {
            self.heard_slot = Some(slot);
            self.heard.clear();
            self.settle = Instant::now() + Duration::from_millis(500);
        }
        if Instant::now() < self.settle {
            return;
        }
        self.heard.push(rms);
        let Some(level) = self.heard.level() else { return };
        let path = self.tone_slot_path.clone();
        let back = self.sh().tone_slot.back;
        if Some(slot) == back {
            // the player's own preset, the level 9D should match; saved now and then, not on every block.
            let recent = self.reference_saved.is_some_and(|t| t.elapsed() < Duration::from_secs(10));
            let mut sh = self.sh();
            if sh.tone_slot.reference.is_some_and(|known| (known - level).abs() < 0.5 || recent) {
                return;
            }
            sh.tone_slot.reference = Some(level);
            sh.tone_slot.save(&path);
            drop(sh);
            self.reference_saved = Some(Instant::now());
        } else if slot == TONE_SLOT {
            let (matching, live, reference) = {
                let sh = self.sh();
                (sh.matching, sh.live.clone(), sh.tone_slot.reference)
            };
            let Some(live) = live.filter(|_| matching) else { return };
            let Some(reference) = reference else {
                if !self.asked_reference {
                    let text = format!("toque um pouco no {} para o {} aprender o volume", self.back_name(), preset::name(TONE_SLOT));
                    self.sh().status(text, false);
                }
                self.asked_reference = true;
                return;
            };
            let volume = preset::volume().shown(&live);
            let off = level - reference;
            let next = if off.abs() <= loudness::TOLERANCE { volume } else { next_volume(volume, off) };
            let back = self.back_name();
            if next == volume {
                self.run(move |w| w.keep_tone_volume(back));
            } else {
                self.run(move |w| w.set_tone_volume(next, off, back));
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
        // a volume set by hand is not undone by the level matching.
        if std::ptr::eq(control, preset::volume()) {
            sh.matching = false;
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

    fn ask(&self, text: String, job: impl FnOnce(&mut Worker) + Send + 'static) {
        self.sh().confirm = Some((text, Box::new(job)));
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
            let _ = jobs.send(Box::new(move |w: &mut Worker| {
                w.run(move |w| {
                    let table = w.pedal()?.read_table()?;
                    std::fs::write(&path, &table).map_err(|e| PedalError::Refused(e.to_string()))?;
                    let mut sh = w.sh();
                    sh.table = Some(table);
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    sh.status(format!("36 presets salvos em {name}"), false);
                    Ok(())
                })
            }));
        });
    }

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
                s.status(format!("{name} não é um backup da Tank-G ({} bytes começando com A5 5A)", tankg::TABLE_SIZE), true);
                wake.request_repaint();
                return;
            }
            let Some(table) = s.table.clone() else { return };
            let changed: Vec<usize> = (0..PRESET_COUNT).filter(|&p| from_table(&backup, p) != from_table(&table, p)).collect();
            if changed.is_empty() {
                s.status(format!("{name} é igual ao que está na pedaleira"), false);
            } else {
                let names: Vec<String> = changed.iter().map(|&p| preset::name(p)).collect();
                let text = format!("Gravar {} presets de {name}: {}?", changed.len(), names.join(" "));
                s.confirm = Some((text, Box::new(move |w: &mut Worker| w.run(move |w| w.restore(backup, changed)))));
            }
            wake.request_repaint();
        });
    }

    // ------------------------------------------------------------------ drawing

    pub fn ui(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        let (connected, connecting, sounding, bypassed, bank, live, dirty, can_edit, editable, status, confirm_text, auto) = {
            let sh = self.sh();
            (
                sh.connected.clone(),
                sh.connecting,
                sh.sounding,
                sh.bypassed,
                sh.bank,
                sh.live.clone(),
                sh.dirty(),
                sh.can_edit(),
                sh.can_edit_preset(),
                sh.status.clone(),
                sh.confirm.as_ref().map(|c| c.0.clone()),
                sh.tone_slot.auto,
            )
        };
        let busy = self.sh().busy;

        ui.horizontal(|ui| {
            theme::head(ui, "PEDALEIRA");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if connected.is_none() && theme::word(ui, "conectar", true, !connecting).clicked() {
                    self.connect(false);
                }
                let device = connected.as_ref().map(|(v, p)| format!("{v} · {p}")).unwrap_or("desconectada".into());
                theme::faint(ui, device);
            });
        });
        ui.add_space(4.0);
        if theme::flag(ui, "● tuning automático", "○ tuning automático", auto, true)
            .on_hover_text("o tom do Claude para a música, gravado no 9D; desligado volta ao preset de antes")
            .clicked()
        {
            self.set_tone_slot(!auto);
        }
        ui.add_space(6.0);
        rule(ui);
        ui.add_space(6.0);

        ui.add_enabled_ui(connected.is_some() && !busy, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(sounding.map(preset::name).unwrap_or("—".into())).font(bold(28.0)).color(BRASS));
                ui.vertical(|ui| {
                    let note = if connected.is_none() {
                        ""
                    } else if sounding.is_none() {
                        "preset não identificado: escolha um abaixo"
                    } else if bypassed {
                        "em bypass"
                    } else {
                        ""
                    };
                    if !note.is_empty() {
                        ui.label(RichText::new(note).font(mono(12.0)).color(FAINT));
                    }
                    if dirty {
                        ui.label(RichText::new("● alterado, não salvo").font(mono(12.0)).color(COPPER));
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::tab(ui, "bypass", bypassed, can_edit)
                        .on_hover_text("desliga todos os efeitos; ao religar, o preset volta como está salvo")
                        .clicked()
                    {
                        let on = !bypassed;
                        self.run(move |w| w.set_bypass(on));
                    }
                });
            });
            let slot_width = (WIDTH - 32.0 - 52.0) / 9.0;
            ui.horizontal(|ui| {
                ui.add_sized(vec2(46.0, 22.0), egui::Label::new(RichText::new("banco").color(FAINT)));
                for b in 1..=9 {
                    if slot_button(ui, &b.to_string(), slot_width, b == bank, sounding.is_some_and(|s| s / 4 + 1 == b)).clicked() {
                        self.sh().bank = b;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.add_sized(vec2(46.0, 22.0), egui::Label::new(RichText::new("preset").color(FAINT)));
                for l in 0..4 {
                    let slot = preset::slot(bank, l);
                    let w = (WIDTH - 32.0 - 52.0) / 4.0;
                    if slot_button(ui, &["A", "B", "C", "D"][l].to_string(), w, false, sounding == Some(slot)).clicked() {
                        self.run(move |w| w.load(slot));
                    }
                }
            });
            ui.horizontal(|ui| {
                if theme::word(ui, "salvar", true, editable && dirty).clicked()
                    && let Some(slot) = sounding
                {
                    self.run(move |w| {
                        w.save_live_to(slot)?;
                        w.sh().status(format!("{} salvo", preset::name(slot)), false);
                        Ok(())
                    });
                }
                let target = self.target;
                if theme::word(ui, "salvar em", false, editable && Some(target) != sounding).clicked()
                    && let Some(from) = sounding
                {
                    let text = format!(
                        "Gravar o som atual de {} em {}? O que está em {} se perde (há backup automático).",
                        preset::name(from),
                        preset::name(target),
                        preset::name(target)
                    );
                    self.ask(text, move |w| {
                        w.run(move |w| {
                            w.save_live_to(target)?;
                            w.sh().status(format!("{} salvo em {}", preset::name(from), preset::name(target)), false);
                            Ok(())
                        })
                    });
                }
                let options: Vec<(usize, String)> = (0..PRESET_COUNT).map(|s| (s, preset::name(s))).collect();
                theme::combo(ui, "pedal-target", 44.0, &mut self.target, &options);
                ui.add_space(4.0);
                if theme::word(ui, "trocar", false, editable && Some(target) != sounding).clicked()
                    && let Some(a) = sounding
                {
                    let lost = if dirty { " As alterações não salvas se perdem." } else { "" };
                    let text = format!("Trocar {} e {} de lugar?{lost}", preset::name(a), preset::name(target));
                    self.ask(text, move |w| w.run(move |w| w.swap(a, target)));
                }
            });
            if let Some(text) = confirm_text {
                egui::Frame::new().fill(ROW).inner_margin(egui::Margin { left: 10, right: 10, top: 8, bottom: 8 }).show(ui, |ui| {
                    let r = ui.max_rect();
                    ui.painter().line_segment([r.left_top() - vec2(10.0, 8.0), r.left_bottom() - vec2(10.0, -8.0)], Stroke::new(2.0, BRASS));
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(text).color(INK));
                    ui.horizontal(|ui| {
                        if theme::word(ui, "confirmar", true, true).clicked() {
                            let job = self.sh().confirm.take().map(|c| c.1);
                            if let Some(job) = job {
                                self.send(job);
                            }
                        }
                        if theme::word(ui, "cancelar", false, true).clicked() {
                            self.sh().confirm = None;
                        }
                    });
                });
            }
        });
        ui.add_space(6.0);
        rule(ui);
        ui.add_space(6.0);

        // the bottom stays: backup, restore and the status.
        let bottom_h = 70.0;
        let blocks_h = (ui.available_height() - bottom_h).max(60.0);
        egui::ScrollArea::vertical().max_height(blocks_h).auto_shrink([false, false]).show(ui, |ui| {
            ui.set_width(WIDTH - 32.0 - 18.0);
            for (i, block) in BLOCKS.iter().enumerate() {
                if i > 0 {
                    ui.add_space(4.0);
                    let r = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), egui::Sense::hover()).0;
                    ui.painter().rect_filled(r, 0.0, theme::alpha(FAINT, 0.5));
                    ui.add_space(4.0);
                }
                let on = live.as_ref().is_some_and(|l| is_on(block, l));
                ui.horizontal(|ui| {
                    ui.label(RichText::new(block.name).font(mono(12.0)).color(if on { BRASS } else { FAINT }).extra_letter_spacing(0.5));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::flag(ui, "● on", "○ off", on, editable).clicked() {
                            self.switch(block, !on);
                        }
                    });
                });
                ui.scope(|ui| {
                    if live.is_some() && !on {
                        ui.multiply_opacity(0.45);
                    }
                    for control in block.controls {
                        self.control_row(ui, control, live.as_ref(), editable);
                    }
                });
            }
        });
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.add_space(8.0);
            if !status.0.is_empty() {
                ui.label(RichText::new(&status.0).color(if status.1 { RUST } else { FAINT }));
            }
            ui.horizontal(|ui| {
                let enabled = connected.is_some() && !busy;
                if theme::word(ui, "backup…", false, enabled).on_hover_text("grava os 36 presets num arquivo .bin (758 bytes)").clicked() {
                    self.backup();
                }
                if theme::word(ui, "restaurar…", false, enabled)
                    .on_hover_text("grava de volta, de um backup, os presets que estiverem diferentes")
                    .clicked()
                {
                    self.pick_restore();
                }
            });
            rule(ui);
        });
    }

    fn control_row(&self, ui: &mut Ui, control: &'static Control, live: Option<&Preset>, editable: bool) {
        // GATE's threshold and the IR slot do nothing while their block is off.
        let active = live.is_none_or(|l| !(on_default(control.offset).is_some() && l[control.offset] == 0));
        let enabled = editable && active;
        ui.horizontal(|ui| {
            ui.add_sized(vec2(64.0, 22.0), egui::Label::new(RichText::new(control.label.to_lowercase()).color(SUBTLE)));
            let Some(live) = live else {
                return;
            };
            let mut shown = control.shown(live);
            if let Some(names) = control.names {
                let mut picked = (shown - control.min).clamp(0, names.len() as i32 - 1) as usize;
                let options: Vec<(usize, String)> = names.iter().enumerate().map(|(i, n)| (i, n.to_string())).collect();
                ui.add_enabled_ui(enabled, |ui| {
                    if theme::combo(ui, control.label, ui.available_width() - 8.0, &mut picked, &options) {
                        self.set_control(control, control.min + picked as i32);
                    }
                });
                return;
            }
            // a zero-means-off control keeps showing the value it gets back when switched on.
            if shown == 0 && control.min > 0 {
                shown = self.sh().remembered.get(&control.offset).copied().or(on_default(control.offset)).unwrap_or(1) as i32;
            }
            let width = ui.available_width() - 40.0;
            let max = control.max.max(shown);
            if theme::knob(ui, width, &mut shown, control.min, max, enabled).changed() {
                self.set_control(control, shown);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(shown.to_string()).color(INK));
            });
        });
    }
}

fn is_on(block: &Block, p: &Preset) -> bool {
    match block.switch_offset {
        Some(offset) => p[offset] != 0,
        None => p[block.controls[0].offset] != 0,
    }
}

fn rule(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().rect_filled(r, 0.0, FAINT);
}

// banks and letters are tabs: picked has the thin bar, the sounding one the thick brass bar.
fn slot_button(ui: &mut Ui, label: &str, width: f32, picked: bool, sounding: bool) -> egui::Response {
    let enabled = ui.is_enabled();
    let (rect, response) = ui.allocate_exact_size(vec2(width - 4.0, 22.0), if enabled { egui::Sense::click() } else { egui::Sense::hover() });
    let color: Color32 = if !enabled {
        FAINT
    } else if sounding || response.hovered() {
        BRASS
    } else if picked {
        INK
    } else {
        SUBTLE
    };
    let font = if sounding { bold(13.0) } else { mono(13.0) };
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, label, font, color);
    if sounding {
        ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - 2.0), rect.max), 0.0, BRASS);
    } else if picked {
        ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - 1.0), rect.max), 0.0, FAINT);
    }
    response
}
