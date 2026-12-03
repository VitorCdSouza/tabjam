//! The bottom dock (docs/ui-handoff.md §9): one at a time, the mixer (volume, mute and solo per track) or the
//! fretboard following the current note.

use eframe::egui::Ui;

use super::App;

/// The dock's own state: the mixer's mutes and solos.
#[derive(Default)]
pub struct DockState {}

impl DockState {
    /// Whether track `i` of `count` is silenced by the mixer (muted, or another track is soloed).
    pub fn muted(&self, _i: usize, _count: usize) -> bool {
        false
    }
}

impl App {
    pub(super) fn bottom_dock(&mut self, _ui: &mut Ui) {}
}
