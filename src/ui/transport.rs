//! The transport (docs/ui-handoff.md §6): the seek bar split by section with the A–B loop, and the controls under it
//! (listening on the left, loop, bars and play in the middle, speed, metronome and count-in on the right).

use eframe::egui::{
    self, Align, Align2, Color32, Layout, Rect, RichText, Sense, Stroke, StrokeKind, Ui, UiBuilder, pos2, vec2,
};

use super::App;
use super::theme::{self, BG, BRASS, FAINT, INK, RUST, SAGE, SUBTLE, bold, mono};
use crate::audio::input::InputChannel;
use crate::music::{format_time, note_name};

// the speeds the old picker offered, in percent of the written tempo.
const SPEEDS: [u32; 9] = [25, 40, 50, 60, 70, 75, 80, 90, 100];

/// The transport's own state (drags on the seek bar, the input combo).
#[derive(Default)]
pub struct TransportState {}

impl App {
    /// ← and →: to the start of the previous or next bar.
    pub(super) fn step_bar(&mut self, _step: i32) {}

    /// L: the A–B loop on or off.
    pub(super) fn toggle_loop(&mut self) {}

    /// Called every frame: back to A when the player passes B.
    pub(super) fn loop_tick(&mut self) {}

    /// The tab in front's loop reaches the player.
    pub(super) fn apply_loop(&mut self) {}

    /// M: the metronome on or off.
    pub(super) fn set_metronome(&mut self, on: bool) {
        self.metronome_on = on;
        self.save_session();
    }

    pub(super) fn transport(&mut self, ui: &mut Ui) {
        let full = ui.max_rect();
        let third = full.width() / 4.0;
        let left = Rect::from_min_max(full.min, pos2(full.left() + third, full.bottom()));
        let middle = Rect::from_min_max(pos2(left.right() + 24.0, full.top()), pos2(full.right() - third - 24.0, full.bottom()));
        let right = Rect::from_min_max(pos2(full.right() - third, full.top()), full.max);

        ui.scope_builder(UiBuilder::new().max_rect(left), |ui| {
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.add_space(6.0);
                let (title, artist) = self.cur.song.as_ref().map(|s| (s.score.title.clone(), s.score.artist.clone())).unwrap_or(("—".into(), String::new()));
                ui.add(egui::Label::new(RichText::new(title).font(bold(13.0)).color(INK)).truncate());
                ui.add(egui::Label::new(RichText::new(artist).color(FAINT)).truncate());
            });
        });

        let middle = Rect::from_center_size(middle.center(), vec2(middle.width().min(640.0), middle.height()));
        let has_song = self.cur.song.is_some();
        let playing = self.playing();
        // the round play keeps the center; the listening play sits to its right, "following"'s only.
        let play = Rect::from_center_size(pos2(middle.center().x, middle.top() + 21.0), vec2(34.0, 34.0));
        let r = ui.interact(play, ui.scope_id().with("play"), if has_song { Sense::click() } else { Sense::hover() });
        let fill = if !has_song {
            FAINT
        } else if r.hovered() {
            BRASS
        } else {
            INK
        };
        ui.painter().circle_filled(play.center(), 17.0, fill);
        if playing && !self.wait_on {
            theme::pause_bars(ui.painter(), play.center(), 10.0, 12.0, BG);
        } else {
            theme::triangle(ui.painter(), play.center(), 10.0, 12.0, BG);
        }
        if r.clicked() {
            // the plain play leaves the listening play, which pauses.
            if self.wait_on {
                self.set_wait(false);
            } else {
                self.play_pause();
            }
        }
        // the speed sits left of the play: slower to learn a part, at the same pitch.
        let speed_rect = Rect::from_min_size(pos2(play.left() - 16.0 - 86.0, play.center().y - 12.0), vec2(86.0, 24.0));
        let options: Vec<(u32, String)> = SPEEDS.iter().map(|s| (*s, format!("{s}%"))).collect();
        let mut speed = self.cur.speed;
        let changed = ui.scope_builder(UiBuilder::new().max_rect(speed_rect), |ui| theme::combo(ui, "speed", 66.0, &mut speed, &options)).inner;
        if changed {
            self.set_speed(speed);
        }
        if self.following {
            let wait = Rect::from_center_size(pos2(play.right() + 14.0 + 13.0, play.center().y), vec2(26.0, 26.0));
            let r = ui
                .interact(wait, ui.scope_id().with("wait"), if has_song { Sense::click() } else { Sense::hover() })
                .on_hover_text("tocar escutando: pausa em cada nota até ela ser tocada na entrada escolhida");
            let p = ui.painter();
            let (ring, icon_color, fill) = if !has_song {
                (FAINT, FAINT, Color32::TRANSPARENT)
            } else if self.wait_on {
                (BRASS, BG, BRASS)
            } else if r.hovered() {
                (BRASS, BRASS, Color32::TRANSPARENT)
            } else {
                (SUBTLE, SUBTLE, Color32::TRANSPARENT)
            };
            p.circle(wait.center(), 12.5, fill, Stroke::new(1.5, ring));
            if self.wait_on {
                theme::pause_bars(p, wait.center(), 8.0, 10.0, icon_color);
            } else {
                theme::triangle(p, wait.center(), 8.0, 10.0, icon_color);
            }
            // a note in its corner.
            let badge = wait.right_bottom() + vec2(-1.0, -2.0);
            p.circle_filled(badge, 6.5, BG);
            p.circle_filled(badge + vec2(-1.5, 2.0), 2.0, BRASS);
            p.line_segment([badge + vec2(0.3, 2.0), badge + vec2(0.3, -4.0)], Stroke::new(1.0, BRASS));
            p.line_segment([badge + vec2(0.3, -4.0), badge + vec2(3.0, -2.0)], Stroke::new(1.0, BRASS));
            if r.clicked() {
                self.set_wait(!self.wait_on);
            }
            let picker = Rect::from_min_size(pos2(wait.right() + 14.0, wait.center().y - 12.0), vec2(160.0, 24.0));
            ui.scope_builder(UiBuilder::new().max_rect(picker), |ui| self.input_picker(ui, "wait-input", 150.0));
        }

        // the seek bar under it, with the times either side.
        let position = self.player.as_ref().map(|p| p.position()).unwrap_or(0.0);
        let end = self.cur.song.as_ref().map(|s| s.timeline.end_ms).unwrap_or(0.0);
        let y = play.bottom() + 12.0;
        let p = ui.painter();
        p.text(pos2(middle.left() + 36.0, y), Align2::RIGHT_CENTER, format_time(position), mono(11.0), SUBTLE);
        p.text(pos2(middle.right() - 36.0, y), Align2::LEFT_CENTER, format_time(end), mono(11.0), SUBTLE);
        let bar = Rect::from_min_max(pos2(middle.left() + 46.0, y - 9.0), pos2(middle.right() - 46.0, y + 9.0));
        let fraction = if end > 0.0 { (position / end) as f32 } else { 0.0 };
        let picked = ui.scope_builder(UiBuilder::new().max_rect(bar), |ui| theme::seek_bar(ui, bar.width(), fraction, has_song).1).inner;
        if let Some(k) = picked {
            self.seek(k as f64 * end);
        }

        // the pedal icon in the corner opens the pedal drawer; only what needs seeing shows beside it.
        ui.scope_builder(UiBuilder::new().max_rect(right), |ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let r = theme::icon(ui, vec2(36.0, 36.0), self.pedal_open, |p, rect, color| pedal_icon(p, rect, color)).on_hover_text("pedaleira");
                if r.clicked() {
                    self.show_pedal(!self.pedal_open);
                }
            });
        });
    }

    // the input the listening reads; the drawer's and the wait's pickers are one choice under two faces.
    fn input_picker(&mut self, ui: &mut Ui, id: &str, width: f32) {
        let options: Vec<(usize, String)> = self.devices.iter().enumerate().map(|(i, d)| (i, d.1.clone())).collect();
        let mut device = self.device;
        if theme::combo(ui, id, width, &mut device, &options) {
            self.device = device;
            if self.input.is_some() {
                self.stop_listening();
                self.start_listening();
            }
        }
    }

    fn info_drawer(&mut self, ui: &mut Ui) {
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            theme::head(ui, "FAIXA");
            ui.add_space(6.0);
            if let Some(song) = &self.cur.song {
                let options: Vec<(usize, String)> = song.score.tracks.iter().enumerate().map(|(i, t)| (i, t.name.clone())).collect();
                let mut track = self.cur.track;
                if theme::combo(ui, "track", 320.0, &mut track, &options) {
                    self.set_track(track);
                }
            } else {
                theme::faint(ui, "—");
            }
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.add_space(16.0);
            theme::head(ui, "ESCUTA");
            ui.add_space(6.0);
            self.input_picker(ui, "input", 240.0);
            let channels: Vec<(InputChannel, String)> = InputChannel::ALL.iter().map(|c| (*c, c.label().to_owned())).collect();
            let mut channel = self.input_channel;
            if theme::combo(ui, "channel", 136.0, &mut channel, &channels) {
                self.input_channel = channel;
                if let Some(i) = &self.input {
                    i.set_channel(channel);
                }
            }
            if theme::tab(ui, "escutar", self.input.is_some(), !self.devices.is_empty()).clicked() {
                if self.input.is_some() {
                    self.stop_listening();
                    if self.wait_on {
                        self.set_wait(false);
                    }
                } else {
                    self.start_listening();
                }
            }
            // rms of a guitar DI sits around 0.01–0.3; a square root spreads that over the bar.
            let level = self.input.as_ref().map(|i| i.last.lock().unwrap().rms).unwrap_or(0.0);
            theme::level(ui, 80.0, (level * 3.0).sqrt().min(1.0) as f32, SAGE);
            ui.add_space(20.0);
            theme::faint(ui, "tocada");
            ui.add_sized(vec2(96.0, 22.0), egui::Label::new(RichText::new(&self.heard_text).font(bold(16.0)).color(INK)));
            theme::faint(ui, "esperada");
            let expected = if self.expected.is_empty() {
                "—".to_owned()
            } else {
                self.expected.iter().map(|m| note_name(*m)).collect::<Vec<_>>().join(" ")
            };
            ui.add_sized(vec2(72.0, 22.0), egui::Label::new(RichText::new(expected).font(bold(16.0)).color(INK)));
            if let Some(hit) = self.result {
                ui.label(RichText::new(if hit { "✓" } else { "✗" }).font(bold(16.0)).color(if hit { SAGE } else { RUST }));
            }
        });
        ui.add_space(8.0);
    }
}

// a pedalboard seen from above: its body, three knobs and two footswitches.
fn pedal_icon(p: &egui::Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let s = Stroke::new(1.3, color);
    let body = Rect::from_center_size(c, vec2(19.5, 14.5));
    p.rect_stroke(body, 2.25, s, StrokeKind::Middle);
    for dx in [-5.25, 0.0, 5.25] {
        p.circle_stroke(c + vec2(dx, -3.75), 0.6, s);
    }
    for dx in [-4.5, 4.5] {
        p.circle_stroke(c + vec2(dx, 3.0), 1.85, s);
    }
}
