//! The song tabs (docs/ui-handoff.md §4.1), shown with two songs or more, and the song strip under them (§4): title
//! and artist, the tracks as tabs, capo, key, and the Mixer and Braço toggles that open the bottom dock.

use eframe::egui::Ui;

use super::App;
use super::theme;

/// The strip's own state (tab drags, the track row's scroll).
#[derive(Default)]
pub struct StripState {}

impl App {
    /// The row of song tabs (§4.1).
    pub(super) fn song_tabs(&mut self, ui: &mut Ui) {
        ui.horizontal_centered(|ui| {
            let mut pick = None;
            for (i, t) in self.tabs.iter().enumerate() {
                if theme::tab(ui, &t.title, i == self.active, true).clicked() {
                    pick = Some(i);
                }
            }
            if let Some(i) = pick {
                self.activate(i);
            }
        });
    }

    /// The song strip (§4).
    pub(super) fn song_strip(&mut self, ui: &mut Ui) {
        ui.horizontal_centered(|ui| {
            if let Some(song) = &self.cur.song {
                let options: Vec<(usize, String)> = song.score.tracks.iter().enumerate().map(|(i, t)| (i, t.name.clone())).collect();
                let mut track = self.cur.track;
                if theme::combo(ui, "track", 320.0, &mut track, &options) {
                    self.set_track(track);
                }
            }
        });
    }
}
