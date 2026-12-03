//! "tuning automático" against the simulated Tank-G: the worker runs on the test's thread (`pump`), and the tones
//! come from an advisor the test answers, never from the `claude` CLI.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use super::*;
use crate::pedal::sim::SimulatedTankG;

#[derive(Default)]
struct Answers {
    ready: HashMap<String, Value>,
    fail: HashMap<String, String>,
    calls: Vec<String>,
}

struct Rig {
    panel: PedalPanel,
    sim: SimulatedTankG,
    answers: Arc<(Mutex<Answers>, Condvar)>,
    dir: PathBuf,
}

const VOLUME: usize = 10;
const GAIN: usize = 6;

// a tone told apart from the others by its AMP Gain.
fn tone(gain: i64) -> Value {
    json!({
        "GATE": {"on": false, "Limiar": 20},
        "AMP": {"on": true, "Tipo": 1, "Gain": gain, "Treble": 70, "Middle": 60, "Bass": 55, "Volume": 80},
        "MOD": {"on": false, "FX": "Chorus", "Speed": 3},
        "DLY": {"on": false, "Mix": 10, "Time": 30},
        "REV": {"on": true, "Decay": 5, "Mix": 2},
        "CAB": {"on": true, "IR": 1},
        "summary": "teste"
    })
}

fn song(id: i64, title: &str) -> ToneRequest {
    ToneRequest { song_id: id, title: title.into(), artist: "Banda".into(), track: "Guitar".into(), instrument: "Electric Guitar".into() }
}

fn drop_dir(dir: &PathBuf) {
    let _ = std::fs::remove_dir_all(dir);
}

impl Rig {
    fn new(auto: bool) -> Rig {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!("tabjam-pedal-test-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        drop_dir(&dir);
        if auto {
            ToneSlotState { auto: true, ..Default::default() }.save(&dir.join("tone-slot.json"));
        }
        let sim = SimulatedTankG::new(None);
        let port = sim.clone();
        let answers: Arc<(Mutex<Answers>, Condvar)> = Arc::default();
        let a = answers.clone();
        // blocks until the test hands out the answer for that request, as a slow `claude` would.
        let advisor = ToneAdvisor::answering(dir.join("tone"), move |r| {
            let (lock, ready) = &*a;
            let mut answers = lock.lock().unwrap();
            answers.calls.push(r.key());
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(why) = answers.fail.remove(&r.key()) {
                    return Err(why);
                }
                if let Some(v) = answers.ready.get(&r.key()) {
                    return Ok(v.clone());
                }
                let left = deadline.checked_duration_since(std::time::Instant::now()).ok_or("sem resposta no teste")?;
                answers = ready.wait_timeout(answers, left).unwrap().0;
            }
        });
        let opener: PortOpener = Arc::new(move || Some(Box::new(port.clone()) as Box<dyn PedalPort>));
        let mut panel = PedalPanel::build(egui::Context::default(), opener, dir.clone(), advisor, false, Some(()));
        panel.settle_time = Duration::ZERO;
        panel.connect(false);
        panel.pump();
        assert!(panel.sh().connected.is_some());
        Rig { panel, sim, answers, dir }
    }

    // the answer for `r`, handed out now (an advisor already waiting gets it).
    fn answer(&self, r: &ToneRequest, gain: i64) {
        let (lock, ready) = &*self.answers;
        lock.lock().unwrap().ready.insert(r.key(), tone(gain));
        ready.notify_all();
    }

    fn fail(&self, r: &ToneRequest, why: &str) {
        let (lock, ready) = &*self.answers;
        lock.lock().unwrap().fail.insert(r.key(), why.into());
        ready.notify_all();
    }

    // a tone already on disk from an earlier session.
    fn cached(&self, r: &ToneRequest, gain: i64) {
        self.answer(r, gain);
        self.panel.advisor.ask(r, &|| false).unwrap();
        self.answers.0.lock().unwrap().calls.clear();
    }

    fn calls(&self) -> Vec<String> {
        self.answers.0.lock().unwrap().calls.clone()
    }

    // the advisor threads' answers in, and the worker run until nothing is left.
    fn settle(&mut self) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !self.panel.asking.is_empty() && std::time::Instant::now() < deadline {
            if let Ok((r, result)) = self.panel.tone_results.1.recv_timeout(Duration::from_millis(50)) {
                self.panel.tone_arrived(r, result);
            }
            self.panel.pump();
        }
        for _ in 0..4 {
            self.panel.update();
            self.panel.pump();
        }
    }

    // the answers that are in, without waiting for those still being made.
    fn settle_ready(&mut self) {
        std::thread::sleep(Duration::from_millis(100));
        for _ in 0..4 {
            self.panel.update();
            self.panel.pump();
        }
    }

    fn poll(&mut self) {
        // the poll waits 1.5 s after an edit from the panel; the test does not.
        self.panel.sh().last_edit = std::time::Instant::now() - Duration::from_secs(10);
        self.panel.send(Worker::poll);
        self.panel.pump();
        self.settle_ready();
    }

    fn stored(&self, slot: usize) -> Preset {
        from_table(&self.sim.0.lock().unwrap().table, slot)
    }

    fn sounding(&self) -> usize {
        self.sim.0.lock().unwrap().sounding
    }

    fn gain_in_9d(&self) -> u8 {
        self.stored(TONE_SLOT)[GAIN]
    }

    fn auto(&self) -> bool {
        self.panel.sh().tone_slot.auto
    }

    fn toasts(&mut self) -> Vec<String> {
        self.panel.take_toasts().into_iter().map(|t| format!("{} | {}", t.title, t.detail)).collect()
    }

    // blocks of the pedal's sound at `rms`, as the level meter sends them.
    fn play(&mut self, rms: f64, blocks: usize) {
        for _ in 0..blocks {
            self.panel.on_level(rms);
        }
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        // 1A is the user's: no automatic path ever writes it.
        if !std::thread::panicking() {
            assert_eq!(self.sim.stores_to(0), 0, "1A was written");
        }
        drop_dir(&self.dir);
    }
}

impl PedalPanel {
    // the queued jobs, run here as the worker thread runs them.
    fn pump(&mut self) {
        loop {
            let job = match &self.jobs {
                Jobs::Inline(queue) => queue.lock().unwrap().pop_front(),
                Jobs::Thread(_) => None,
            };
            let Some(job) = job else { break };
            let worker = self.worker.as_mut().unwrap();
            job(worker);
            worker.after_job();
            worker.sh().queued -= 1;
        }
    }
}

#[test]
fn tabs_a_b_a_write_each_tone_and_load_9d() {
    let mut rig = Rig::new(true);
    let (a, b) = (song(1, "Alfa"), song(2, "Beta"));
    rig.cached(&a, 11);
    rig.cached(&b, 22);
    for (r, gain) in [(&a, 11), (&b, 22), (&a, 11)] {
        rig.panel.set_song(Some(r.clone()));
        rig.settle();
        assert_eq!(rig.gain_in_9d(), gain, "9D holds {}", r.title);
        assert_eq!(rig.sounding(), TONE_SLOT);
        assert_eq!(rig.sim.0.lock().unwrap().live[GAIN], gain as u8, "9D sounds {}", r.title);
    }
    assert_eq!(rig.sim.loads().iter().filter(|&&s| s == TONE_SLOT).count(), 3, "9D loaded on each switch");
    assert!(rig.calls().is_empty(), "cached tones are not asked again");
    assert_eq!(rig.panel.chip(), PedalChip { preset: "9D".into(), state: ChipState::Auto });
    assert_eq!(rig.panel.sh().tone_slot.back, Some(0), "the preset from before is remembered");
}

#[test]
fn a_late_tone_waits_for_its_tab() {
    let mut rig = Rig::new(true);
    let (a, b) = (song(1, "Alfa"), song(2, "Beta"));
    rig.cached(&b, 22);
    rig.panel.set_song(Some(a.clone()));
    rig.settle_ready();
    assert_eq!(rig.panel.tone_state(1), TabTone::Generating);
    assert_eq!(rig.sounding(), 0, "the pedal stays on the preset that was sounding");
    assert_eq!(rig.sim.stores_to(TONE_SLOT), 0);

    rig.panel.set_song(Some(b.clone()));
    rig.settle_ready();
    assert_eq!(rig.gain_in_9d(), 22);
    assert_eq!(rig.panel.tone_state(1), TabTone::Generating, "A's tone keeps being made in the back");
    let stores = rig.sim.stores_to(TONE_SLOT);

    rig.answer(&a, 11);
    rig.settle();
    assert_eq!(rig.panel.tone_state(1), TabTone::Idle);
    assert_eq!(rig.gain_in_9d(), 22, "A's tone does not reach 9D while B is the active tab");
    assert_eq!(rig.sim.stores_to(TONE_SLOT), stores);
    assert_eq!(rig.sim.0.lock().unwrap().live[GAIN], 22);

    rig.panel.set_song(Some(a.clone()));
    rig.settle();
    assert_eq!(rig.gain_in_9d(), 11, "A's tone is used once A is active");
    assert_eq!(rig.calls(), vec![a.key()], "and was asked for once");
}

#[test]
fn tones_wait_while_the_song_plays() {
    let mut rig = Rig::new(true);
    let a = song(1, "Alfa");
    rig.cached(&a, 11);
    rig.panel.set_audio_playing(true);
    rig.panel.set_song(Some(a.clone()));
    rig.settle();
    assert_eq!(rig.sim.stores_to(TONE_SLOT), 0, "nothing written while playing");
    assert_eq!(rig.sounding(), 0);
    rig.panel.set_audio_playing(false);
    rig.settle();
    assert_eq!(rig.gain_in_9d(), 11);
    assert_eq!(rig.sounding(), TONE_SLOT);
}

#[test]
fn off_goes_back_only_while_9d_sounds() {
    let mut rig = Rig::new(true);
    let a = song(1, "Alfa");
    rig.cached(&a, 11);
    rig.panel.set_song(Some(a.clone()));
    rig.settle();
    assert_eq!(rig.sounding(), TONE_SLOT);
    rig.panel.set_tone_slot(false);
    rig.settle();
    assert_eq!(rig.sounding(), 0, "back to 1A");

    // on again with a tone still being made: the pedal never left 2A, and off leaves it there.
    let b = song(2, "Beta");
    rig.panel.choose(4);
    rig.settle();
    rig.panel.set_song(Some(b.clone()));
    rig.panel.set_tone_slot(true);
    rig.settle_ready();
    assert_eq!(rig.panel.tone_state(2), TabTone::Generating);
    let loads = rig.sim.loads().len();
    rig.panel.set_tone_slot(false);
    rig.settle_ready();
    assert_eq!(rig.sim.loads().len(), loads, "nothing loaded: 9D was not sounding");
    assert_eq!(rig.sounding(), 4);
    assert_eq!(rig.panel.tone_state(2), TabTone::Idle);
    rig.answer(&b, 22);
    rig.settle();
    assert_eq!(rig.sounding(), 4, "a tone that comes in with the tuning off stays in the cache");
    assert_ne!(rig.gain_in_9d(), 22);
}

#[test]
fn drums_leave_the_pedal_as_it_is() {
    let mut rig = Rig::new(true);
    let a = song(1, "Alfa");
    rig.cached(&a, 11);
    rig.panel.set_song(None);
    rig.settle();
    assert_eq!(rig.sounding(), 0);
    assert_eq!(rig.sim.stores_to(TONE_SLOT), 0);
    rig.panel.set_song(Some(a.clone()));
    rig.settle();
    let stores = rig.sim.stores_to(TONE_SLOT);
    let loads = rig.sim.loads().len();
    rig.panel.set_song(None);
    rig.settle();
    assert_eq!((rig.sim.stores_to(TONE_SLOT), rig.sim.loads().len()), (stores, loads));
    assert_eq!(rig.gain_in_9d(), 11);
}

#[test]
fn the_volume_found_lands_under_its_own_tab() {
    let mut rig = Rig::new(true);
    let (a, b) = (song(1, "Alfa"), song(2, "Beta"));
    rig.cached(&a, 11);
    rig.cached(&b, 22);
    rig.panel.meter_on.store(true, Ordering::Relaxed);
    rig.panel.set_song(Some(a.clone()));
    rig.settle();
    // the level of 1A, the preset from before, as measured while the player played on it.
    rig.panel.sh().tone_slot.reference = Some(-20.0);
    // 6 dB under Claude's 80 while unmatched.
    assert_eq!(rig.stored(TONE_SLOT)[VOLUME], 40);
    assert_eq!(rig.panel.sh().matching, Some(a.key()));

    // A plays at the reference: the keep is queued for A, and the tab changes before it runs.
    rig.play(0.1, 30);
    assert_eq!(rig.panel.sh().queued, 1);
    rig.panel.set_song(Some(b.clone()));
    rig.settle();
    assert_eq!(rig.gain_in_9d(), 22);
    let volumes = rig.panel.sh().tone_slot.volumes.clone().unwrap_or_default();
    assert!(volumes.is_empty(), "A's measurement saved nothing once B was active: {volumes:?}");

    // half a measurement on B, then back to A: A starts from nothing.
    rig.play(0.2, 20);
    rig.panel.set_song(Some(a.clone()));
    rig.settle();
    rig.play(0.2, 10);
    assert_eq!(rig.panel.sh().queued, 0, "B's blocks did not count for A");

    // A, 6 dB loud: the step goes to A's 9D; then matched, the volume is kept under A's key.
    rig.play(0.2, 20);
    rig.settle();
    let v = rig.sim.0.lock().unwrap().live[VOLUME];
    assert_eq!(v, 20, "6 dB loud halves the volume");
    rig.play(0.1, 30);
    rig.settle();
    let volumes = rig.panel.sh().tone_slot.volumes.clone().unwrap_or_default();
    assert_eq!(volumes.get(&a.key()), Some(&20));
    assert_eq!(volumes.get(&b.key()), None);
    assert_eq!(rig.stored(TONE_SLOT)[VOLUME], 20, "and stored in 9D");

    // next time A comes in at that volume, matched.
    rig.panel.set_song(Some(b.clone()));
    rig.settle();
    rig.panel.set_last_switch(Some(("Beta".into(), 83_000.0)));
    rig.panel.set_song(Some(a.clone()));
    rig.settle();
    assert_eq!(rig.stored(TONE_SLOT)[VOLUME], 20);
    let toasts = rig.toasts();
    assert!(toasts.last().is_some_and(|t| t == "Timbre de Alfa no 9D | Beta pausada em 1:23 · volume igualado"), "{toasts:?}");
}

#[test]
fn a_volume_step_for_a_tab_in_the_back_is_dropped() {
    let mut rig = Rig::new(true);
    let (a, b) = (song(1, "Alfa"), song(2, "Beta"));
    rig.cached(&a, 11);
    rig.cached(&b, 22);
    rig.panel.meter_on.store(true, Ordering::Relaxed);
    rig.panel.set_song(Some(a.clone()));
    rig.settle();
    rig.panel.sh().tone_slot.reference = Some(-20.0);
    rig.play(0.025, 30);
    assert_eq!(rig.panel.sh().queued, 1, "a step up for A is queued");
    let before = rig.sim.0.lock().unwrap().live[VOLUME];
    rig.panel.set_song(Some(b.clone()));
    // the song plays on B, so B's tone waits: only A's queued step could move the volume now, and it must not.
    rig.panel.set_audio_playing(true);
    rig.settle();
    assert_eq!(rig.sim.0.lock().unwrap().live[VOLUME], before, "A's step is dropped once B is in front");
    rig.panel.set_audio_playing(false);
    rig.settle();
    assert_eq!(rig.sim.0.lock().unwrap().live[VOLUME], 40, "B's 9D starts at its own volume, not A's step");
}

#[test]
fn restore_never_writes_9d() {
    let mut rig = Rig::new(false);
    let mut backup = rig.sim.0.lock().unwrap().table.clone();
    let at = |s: usize| 2 + s * preset::SIZE + GAIN;
    backup[at(4)] = 7;
    backup[at(TONE_SLOT)] = 9;
    rig.panel.sh().restore = Some(RestoreOffer { name: "b.bin".into(), backup, slots: vec![4, TONE_SLOT] });
    rig.panel.restore();
    rig.settle();
    assert_eq!(rig.stored(4)[GAIN], 7);
    assert_eq!(rig.sim.stores_to(TONE_SLOT), 0);
}

#[test]
fn copy_9d_makes_a_common_preset() {
    let mut rig = Rig::new(true);
    let a = song(1, "Alfa");
    rig.cached(&a, 11);
    rig.panel.set_song(Some(a.clone()));
    rig.settle();
    let sounding = rig.stored(TONE_SLOT);
    rig.panel.start_copy_tone_slot();
    assert_eq!(rig.panel.view.selected, Some(TONE_SLOT - 1));
    rig.panel.copy_tone_slot(TONE_SLOT - 1);
    rig.settle();
    assert_eq!(rig.stored(TONE_SLOT - 1), sounding);
    assert_eq!(rig.sounding(), TONE_SLOT - 1, "the copy sounds");
    assert!(!rig.auto(), "and the tuning is off");
    // a tab switch now leaves the pedal alone.
    let b = song(2, "Beta");
    rig.cached(&b, 22);
    rig.panel.set_song(Some(b));
    rig.settle();
    assert_eq!(rig.sounding(), TONE_SLOT - 1);
    assert_eq!(rig.gain_in_9d(), 11);
}

#[test]
fn nine_d_is_never_a_save_target_nor_edited() {
    let mut rig = Rig::new(true);
    let a = song(1, "Alfa");
    rig.cached(&a, 11);
    rig.panel.set_song(Some(a.clone()));
    rig.settle();
    let stores = rig.sim.stores_to(TONE_SLOT);
    rig.panel.set_control(&preset::BLOCKS[1].controls[1], 99);
    rig.panel.switch(&preset::BLOCKS[2], true);
    rig.settle();
    assert_eq!(rig.sim.0.lock().unwrap().live[GAIN], 11, "the panel does not edit 9D");
    assert!(!rig.panel.sh().dirty());
    rig.panel.choose(0);
    rig.settle();
    rig.panel.save_to(TONE_SLOT);
    rig.settle();
    assert_eq!(rig.sim.stores_to(TONE_SLOT), stores, "nothing saved to 9D by hand");
    assert!(rig.toasts().iter().any(|t| t.starts_with("A pedaleira recusou")));
}

#[test]
fn presets_chosen_on_the_pedal_turn_the_tuning_off_and_on() {
    let mut rig = Rig::new(true);
    let a = song(1, "Alfa");
    rig.cached(&a, 11);
    rig.panel.set_song(Some(a.clone()));
    rig.settle();
    let loads = rig.sim.loads().len();
    rig.sim.footswitch(4);
    rig.poll();
    assert!(!rig.auto(), "another preset turns it off");
    assert_eq!(rig.sounding(), 4);
    assert_eq!(rig.sim.loads().len(), loads, "and nothing is loaded back");
    let b = song(2, "Beta");
    rig.cached(&b, 22);
    rig.panel.set_song(Some(b.clone()));
    rig.settle();
    assert_eq!(rig.gain_in_9d(), 11, "off, a tab switch does not touch the pedal");
    rig.sim.footswitch(TONE_SLOT);
    rig.poll();
    rig.settle();
    assert!(rig.auto(), "9D turns it on");
    assert_eq!(rig.gain_in_9d(), 22, "with the active tab's tone");
    assert_eq!(rig.panel.sh().tone_slot.back, Some(4));
}

#[test]
fn knobs_moved_on_the_pedal_bring_the_tone_back() {
    let mut rig = Rig::new(true);
    let a = song(1, "Alfa");
    rig.cached(&a, 11);
    rig.panel.set_song(Some(a.clone()));
    rig.settle();
    rig.sim.turn_knob(GAIN, 99);
    rig.panel.set_audio_playing(true);
    rig.poll();
    assert_eq!(rig.sim.0.lock().unwrap().live[GAIN], 99, "not while the song plays");
    rig.panel.set_audio_playing(false);
    rig.settle();
    assert_eq!(rig.sim.0.lock().unwrap().live[GAIN], 11);
    assert_eq!(rig.gain_in_9d(), 11);
}

#[test]
fn a_failed_tone_is_asked_again() {
    let mut rig = Rig::new(true);
    let a = song(1, "Alfa");
    rig.fail(&a, "o claude não respondeu");
    rig.panel.set_song(Some(a.clone()));
    rig.settle();
    assert_eq!(rig.panel.tone_state(1), TabTone::Failed("o claude não respondeu".into()));
    assert_eq!(rig.sounding(), 0);
    assert!(rig.toasts().iter().any(|t| t.starts_with("Sem timbre para Alfa")));
    rig.answer(&a, 11);
    rig.panel.retry_tone();
    rig.settle();
    assert_eq!(rig.panel.tone_state(1), TabTone::Idle);
    assert_eq!(rig.gain_in_9d(), 11);
    assert!(rig.toasts().iter().any(|t| t.starts_with("Timbre de Alfa no 9D")));
}

#[test]
fn choosing_9d_turns_the_tuning_on() {
    let mut rig = Rig::new(false);
    let a = song(1, "Alfa");
    rig.cached(&a, 11);
    rig.panel.set_song(Some(a.clone()));
    rig.settle();
    assert_eq!(rig.sim.stores_to(TONE_SLOT), 0, "off: the pedal is left alone");
    rig.panel.choose(TONE_SLOT);
    rig.settle();
    assert!(rig.auto());
    assert_eq!(rig.gain_in_9d(), 11);
    assert_eq!(rig.sounding(), TONE_SLOT);
    rig.panel.choose(4);
    rig.settle();
    assert!(!rig.auto(), "any other preset turns it off");
    assert_eq!(rig.sounding(), 4);
}

#[test]
fn the_chip_follows_the_pedal() {
    let mut rig = Rig::new(false);
    assert_eq!(rig.panel.chip(), PedalChip { preset: "1A".into(), state: ChipState::Saved });
    rig.panel.set_control(&preset::BLOCKS[1].controls[1], 3);
    rig.settle();
    assert_eq!(rig.panel.chip().state, ChipState::Changed);
    rig.panel.discard();
    rig.settle();
    assert_eq!(rig.panel.chip().state, ChipState::Saved);
    rig.panel.toggle_bypass();
    rig.settle();
    assert_eq!(rig.panel.chip(), PedalChip { preset: "1A".into(), state: ChipState::Bypass });
    rig.panel.toggle_bypass();
    rig.settle();
    assert_eq!(rig.panel.chip().state, ChipState::Saved);
    rig.sim.0.lock().unwrap().unplugged = true;
    rig.poll();
    assert_eq!(rig.panel.chip(), PedalChip { preset: "—".into(), state: ChipState::Disconnected });
}
