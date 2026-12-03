//! The bottom dock (docs/ui-handoff.md §9): one at a time, the mixer (mute and solo per track) or the fretboard
//! following the current note. The Mixer and Braço toggles of the song strip open it; Esc or its ✗ closes it.
//!
//! The mixer has no volume: the player takes each channel's volume only when a song loads, and changing it live
//! would need a call the player does not have.

use std::collections::HashMap;

use eframe::egui::{self, Align2, Color32, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use super::song_strip::{fade, track_codes};
use super::widgets::{self, icon, elide, text_width};
use super::{App, Dock};
use crate::music::pitch_class;
use crate::theme::{color::*, font, radius, text};

// the left column with the dock's name and its ✗.
const TITLE_W: f32 = 200.0;
const PAD: f32 = 20.0;
const COLUMN_W: f32 = 168.0;
const COLUMN_GAP: f32 = 8.0;
// the fretboard shows at least this many frets, and at most this many.
const FRETS_MIN: i32 = 15;
const FRETS_MAX: i32 = 24;

/// Whether a track is silenced by the mixer: muted, or another is soloed and it is not.
pub fn silenced(mute: &[bool], solo: &[bool], i: usize, count: usize) -> bool {
    let soloing = (0..count).any(|j| solo.get(j).copied().unwrap_or(false));
    mute.get(i).copied().unwrap_or(false) || soloing && !solo.get(i).copied().unwrap_or(false)
}

/// The dock's own state: each song's mutes and solos, the mixer's scroll, the fretboard's beats.
#[derive(Default)]
pub struct DockState {
    // by songsterr id: track indices mean nothing across songs.
    mixes: HashMap<i64, Mix>,
    mixer_scroll: f32,
    // the shown track's beats with notes, made once per (song, track, capo).
    beats: Option<((i64, usize, i32), FretTrack)>,
}

#[derive(Default)]
struct Mix {
    mute: Vec<bool>,
    solo: Vec<bool>,
}

struct FretTrack {
    beats: Vec<FretBeat>,
    // the highest fret the track reaches, counted from the nut.
    top: i32,
}

struct FretBeat {
    start: f64,
    end: f64,
    // (string, fret from the capo, dead).
    notes: Vec<(usize, i32, bool)>,
    chord: Option<String>,
}

impl DockState {
    /// Whether track `i` of `count` in song `song` is silenced by the mixer (muted, or another track is soloed).
    pub fn muted(&self, song: i64, i: usize, count: usize) -> bool {
        self.mixes.get(&song).is_some_and(|m| silenced(&m.mute, &m.solo, i, count))
    }
}

impl App {
    pub(super) fn bottom_dock(&mut self, ui: &mut Ui) {
        let Some(dock) = self.dock else { return };
        let rect = ui.max_rect();
        let p = ui.painter().clone();
        // the dock's top edge.
        p.hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0, LINE));

        // left column: what this dock is, and its ✗.
        let title = Rect::from_min_size(rect.min + vec2(PAD, PAD), vec2(TITLE_W - PAD, rect.height() - 2.0 * PAD));
        let (name, about) = match dock {
            Dock::Mixer => ("Mixer", "Mudo e solo por faixa"),
            Dock::Fretboard => ("Braço", "A nota atual no braço"),
        };
        widgets::overline(&p, title.left_top(), Align2::LEFT_TOP, name, TEXT_3);
        p.text(title.left_top() + vec2(0.0, 22.0), Align2::LEFT_TOP, about, text::label(), TEXT_2);
        let close = Rect::from_min_size(pos2(title.left() - 10.0, title.bottom() - 44.0), vec2(44.0, 44.0));
        let r = ui.interact(close, ui.scope_id().with("dock-close"), Sense::click()).on_hover_text("Fechar (Esc)");
        if r.hovered() {
            p.rect_filled(close, radius::MD, BG_2);
        }
        icon::close(&p, Rect::from_center_size(close.center(), vec2(20.0, 20.0)), if r.hovered() { TEXT_1 } else { TEXT_2 });
        if r.clicked() {
            self.dock = None;
            return;
        }

        let body = Rect::from_min_max(pos2(rect.left() + TITLE_W, rect.top() + PAD), pos2(rect.right() - PAD, rect.bottom() - PAD));
        if self.cur.song.is_none() {
            p.text(body.center(), Align2::CENTER_CENTER, "Abra uma música para usar o dock", text::body(), TEXT_3);
            return;
        }
        match dock {
            Dock::Mixer => self.mixer(ui, body),
            Dock::Fretboard => self.fretboard(ui, body, title),
        }
    }

    // §9 "Mixer": one column per track with its mute (M) and solo (S).
    fn mixer(&mut self, ui: &mut Ui, view: Rect) {
        let Some(song) = &self.cur.song else { return };
        let id = song.meta.song_id;
        let count = song.score.tracks.len();
        let kinds: Vec<(&str, bool, bool)> = song
            .score
            .tracks
            .iter()
            .enumerate()
            .map(|(i, t)| (song.meta.tracks.get(i).map(|m| m.instrument.as_str()).unwrap_or(""), t.is_drums, t.is_vocal))
            .collect();
        let codes = track_codes(&kinds);
        let names: Vec<(String, String, bool)> =
            song.score.tracks.iter().enumerate().map(|(i, t)| (t.name.clone(), kinds[i].0.to_owned(), t.is_vocal)).collect();
        let shown = self.cur.track;

        let content = count as f32 * (COLUMN_W + COLUMN_GAP) - COLUMN_GAP;
        let hover = ui.interact(view, ui.scope_id().with("mixer"), Sense::hover());
        if content > view.width() && hover.contains_pointer() {
            let d = ui.input(|i| i.smooth_scroll_delta);
            self.dock_state.mixer_scroll -= d.x + d.y;
            ui.input_mut(|i| i.smooth_scroll_delta = egui::Vec2::ZERO);
        }
        self.dock_state.mixer_scroll = self.dock_state.mixer_scroll.clamp(0.0, (content - view.width()).max(0.0));
        let scroll = self.dock_state.mixer_scroll;

        let mix = self.dock_state.mixes.entry(id).or_default();
        mix.mute.resize(count, false);
        mix.solo.resize(count, false);
        let p = ui.painter().with_clip_rect(view);
        let mut changed = false;
        for (i, (name, instrument, vocal)) in names.iter().enumerate() {
            let col = Rect::from_min_size(pos2(view.left() - scroll + i as f32 * (COLUMN_W + COLUMN_GAP), view.top()), vec2(COLUMN_W, view.height()));
            if !col.intersects(view) {
                continue;
            }
            let silent = *vocal || silenced(&mix.mute, &mix.solo, i, count);
            let on = i == shown;
            p.rect(col, radius::LG, BG_2, Stroke::new(if on { 2.0 } else { 1.0 }, if on { ACCENT } else { LINE }), StrokeKind::Inside);
            // code tag and name, then the instrument.
            let code_font = font::mono_bold(11.0);
            let tag_w = text_width(&p, &codes[i], &code_font) + 12.0;
            let tag = Rect::from_min_size(col.left_top() + vec2(12.0, 14.0), vec2(tag_w, 20.0));
            p.rect_filled(tag, 4, if on { ACCENT } else { BG_3 });
            p.text(tag.center(), Align2::CENTER_CENTER, &codes[i], code_font, if on { ON_ACCENT } else { TEXT_2 });
            let name_font = font::ui_semibold(16.0);
            let shown_name = elide(&p, name, &name_font, col.right() - tag.right() - 20.0);
            p.text(pos2(tag.right() + 8.0, tag.center().y), Align2::LEFT_CENTER, shown_name, name_font, if silent { TEXT_3 } else { TEXT_1 });
            let instrument = elide(&p, instrument, &text::label(), COLUMN_W - 24.0);
            p.text(col.left_top() + vec2(12.0, 44.0), Align2::LEFT_TOP, instrument, text::label(), TEXT_3);
            let state = if *vocal {
                "Voz: fica muda"
            } else if mix.mute[i] {
                "Mudo"
            } else if mix.solo[i] {
                "Solo"
            } else if silent {
                "Calada pelo solo"
            } else {
                "Tocando"
            };
            p.text(col.left_top() + vec2(12.0, 66.0), Align2::LEFT_TOP, state, text::caption(), if silent { TEXT_3 } else { TEXT_2 });

            // M and S, 44 high, side by side at the bottom.
            let bw = (COLUMN_W - 24.0 - 8.0) / 2.0;
            let m = Rect::from_min_size(pos2(col.left() + 12.0, col.bottom() - 12.0 - 44.0), vec2(bw, 44.0));
            let s = Rect::from_min_size(pos2(m.right() + 8.0, m.top()), vec2(bw, 44.0));
            let enabled = !*vocal;
            for (r, label, is_solo) in [(m, "M", false), (s, "S", true)] {
                let vis = r.intersect(view);
                if vis.width() <= 0.0 {
                    continue;
                }
                let resp = ui.interact(vis, ui.scope_id().with(("mix", i, label)), if enabled { Sense::click() } else { Sense::hover() });
                let lit = if is_solo { mix.solo[i] } else { mix.mute[i] };
                // solo is a selection (brass); mute is drawn as a pressed key, never as an error.
                let (fill, stroke, fg) = if !enabled {
                    (BG_1, Stroke::new(1.0, LINE_FAINT), TEXT_OFF)
                } else if lit && is_solo {
                    (ACCENT, Stroke::NONE, ON_ACCENT)
                } else if lit {
                    (LINE_STRONG, Stroke::new(2.0, TEXT_2), TEXT_1)
                } else if resp.hovered() {
                    (BG_3, Stroke::new(1.0, LINE_STRONG), TEXT_1)
                } else {
                    (BG_1, Stroke::new(1.0, LINE), TEXT_2)
                };
                p.rect(r, radius::MD, fill, stroke, StrokeKind::Inside);
                p.text(r.center(), Align2::CENTER_CENTER, label, font::ui_bold(17.0), fg);
                let resp = resp.on_hover_text(if is_solo { "Solo: só as faixas em solo tocam" } else { "Mudo: esta faixa não toca" });
                if resp.clicked() {
                    if is_solo {
                        mix.solo[i] = !mix.solo[i];
                    } else {
                        mix.mute[i] = !mix.mute[i];
                    }
                    changed = true;
                }
            }
        }
        if content > view.width() {
            if scroll > 0.5 {
                fade(ui.painter(), Rect::from_min_size(view.min, vec2(28.0, view.height())), BG_1, true);
            }
            if scroll < content - view.width() - 0.5 {
                fade(ui.painter(), Rect::from_min_size(pos2(view.right() - 28.0, view.top()), vec2(28.0, view.height())), BG_1, false);
            }
        }
        if changed {
            self.apply_mutes();
        }
    }

    // §9 "Braço": the neck with the notes of the beat under the cursor in their strings' colours, and the next
    // beat's as rings.
    fn fretboard(&mut self, ui: &mut Ui, view: Rect, title: Rect) {
        let position = self.position();
        let Some(song) = &self.cur.song else { return };
        let Some(track) = song.score.tracks.get(self.cur.track) else { return };
        let p = ui.painter().clone();
        if track.is_drums || track.strings() == 0 {
            p.text(view.center(), Align2::CENTER_CENTER, "A bateria não tem braço: escolha outra faixa", text::body(), TEXT_3);
            return;
        }
        let key = (song.meta.song_id, self.cur.track, song.built_capo);
        if self.dock_state.beats.as_ref().is_none_or(|(k, _)| *k != key) {
            self.dock_state.beats = Some((key, fret_track(song, self.cur.track)));
        }
        let Some((_, ft)) = &self.dock_state.beats else { return };
        let strings = track.strings();
        let capo = track.capo.max(0);
        let frets = (ft.top + 1).clamp(FRETS_MIN, FRETS_MAX).max(capo + 5);

        // the beats sounding now, and the next start after them.
        let end = ft.beats.partition_point(|b| b.start <= position + 0.5);
        let now: Vec<&FretBeat> = ft.beats[..end].iter().rev().take(64).filter(|b| b.end > position).collect();
        let next_start = ft.beats.get(end).map(|b| b.start);
        let next: Vec<&FretBeat> = ft.beats[end..].iter().take_while(|b| Some(b.start) == next_start).collect();

        // the chord of the moment, under the dock's name.
        if let Some(chord) = now.iter().find_map(|b| b.chord.as_ref()) {
            p.text(title.left_top() + vec2(0.0, 52.0), Align2::LEFT_TOP, chord, text::chip_value(), ACCENT);
        }

        // geometry: string names, the open column, the nut, then frets spaced as on a real neck.
        let names_w = 28.0;
        let open_w = 40.0;
        let neck = Rect::from_min_max(pos2(view.left() + names_w + open_w, view.top() + 4.0), pos2(view.right(), view.bottom() - 22.0));
        let scale = |n: i32| (1.0 - 2f32.powf(-(n as f32) / 12.0)) / (1.0 - 2f32.powf(-(frets as f32) / 12.0));
        let fret_x = |n: i32| neck.left() + neck.width() * scale(n);
        let gap = neck.height() / strings as f32;
        let string_y = |s: usize| neck.top() + gap * (s as f32 + 0.5);
        let open_x = neck.left() - open_w / 2.0;
        let note_x = |abs: i32| if abs <= 0 { open_x } else { (fret_x(abs - 1) + fret_x(abs)) / 2.0 };

        p.rect_filled(neck, radius::SM, BG_2);
        // inlays, then the fret wires and their numbers.
        for n in 1..=frets {
            let x = (fret_x(n - 1) + fret_x(n)) / 2.0;
            if n % 12 == 0 {
                p.circle_filled(pos2(x, neck.top() + neck.height() * 0.3), 5.0, LINE);
                p.circle_filled(pos2(x, neck.top() + neck.height() * 0.7), 5.0, LINE);
            } else if [3, 5, 7, 9].contains(&(n % 12)) {
                p.circle_filled(pos2(x, neck.center().y), 5.0, LINE);
            }
            if [1, 3, 5, 7, 9, 12, 15, 17, 19, 21, 24].contains(&n) {
                p.text(pos2(x, view.bottom() - 9.0), Align2::CENTER_CENTER, n.to_string(), text::kbd(), TEXT_3);
            }
            p.vline(fret_x(n), neck.y_range(), Stroke::new(2.0, LINE_STRONG));
        }
        p.rect_filled(Rect::from_min_max(pos2(neck.left() - 3.0, neck.top()), pos2(neck.left() + 2.0, neck.bottom())), 1, LINE_BAR);

        // the strings, thicker as they go low, with their open names on the left.
        for s in 0..strings {
            let c = lane_color(strings - 1 - s, strings);
            let y = string_y(s);
            let width = 1.0 + 1.5 * s as f32 / (strings.max(2) - 1) as f32;
            p.hline(neck.left() - open_w..=neck.right(), y, Stroke::new(width, with_alpha(c, 0.55)));
            // the string's own name, as a guitarist calls it, capo or not.
            let open = track.tuning.get(s).copied().unwrap_or(40);
            p.text(pos2(view.left() + names_w / 2.0, y), Align2::CENTER_CENTER, pitch_class(open), font::mono_bold(13.0), c);
        }

        // the capo, a bar just behind its fret.
        if capo > 0 {
            let x = fret_x(capo) - (fret_x(capo) - fret_x(capo - 1)) * 0.25;
            let bar = Rect::from_center_size(pos2(x, neck.center().y), vec2(8.0, neck.height() + 6.0));
            p.rect(bar, 4, LINE_BAR, Stroke::new(1.0, TEXT_3), StrokeKind::Inside);
        }

        let r = (gap * 0.42).min(14.0);
        // the next beat's notes first, so the ones sounding sit over them.
        for b in &next {
            for &(s, f, _) in &b.notes {
                let c = lane_color(strings - 1 - s.min(strings - 1), strings);
                let at = pos2(note_x(capo + f), string_y(s.min(strings - 1)));
                p.circle_stroke(at, r - 1.0, Stroke::new(2.0, with_alpha(c, 0.5)));
            }
        }
        for b in &now {
            for &(s, f, dead) in &b.notes {
                let s = s.min(strings - 1);
                let c = lane_color(strings - 1 - s, strings);
                let at = pos2(note_x(capo + f), string_y(s));
                if dead {
                    p.circle_stroke(at, r - 1.0, Stroke::new(2.0, c));
                    p.text(at, Align2::CENTER_CENTER, "x", font::mono_bold(13.0), c);
                } else {
                    p.circle_filled(at, r, c);
                    p.text(at, Align2::CENTER_CENTER, f.to_string(), font::mono_bold(13.0), BG_DEEP);
                }
            }
        }
    }
}

// the shown track's beats with notes, sorted by start, for the fretboard.
fn fret_track(song: &super::Song, t: usize) -> FretTrack {
    let track = &song.score.tracks[t];
    let mut beats = vec![];
    let mut top = 0;
    for pb in song.timeline.beats(&song.score, t) {
        let beat = &track.bars[pb.bar].voices[pb.voice].beats[pb.beat];
        if beat.rest || beat.notes.is_empty() {
            continue;
        }
        let notes: Vec<(usize, i32, bool)> =
            beat.notes.iter().filter(|n| n.articulation.is_none() && n.fret >= 0).map(|n| (n.string, n.fret, n.dead)).collect();
        top = notes.iter().map(|n| n.1 + track.capo.max(0)).fold(top, i32::max);
        beats.push(FretBeat { start: pb.start_ms, end: pb.end_ms, notes, chord: beat.chord.clone() });
    }
    beats.sort_by(|a, b| a.start.total_cmp(&b.start));
    FretTrack { beats, top }
}

// a string's colour by its lane from the low side, as the highway colours its lanes (more than six wrap around).
fn lane_color(lane: usize, lanes: usize) -> Color32 {
    let n = LANES.len();
    LANES[if lanes <= n { lane.min(n - 1) } else { (lane + n - (lanes - n) % n) % n }]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mute_and_solo() {
        let none = [false; 3];
        assert!(!silenced(&none, &none, 1, 3));
        assert!(silenced(&[false, true, false], &none, 1, 3));
        // a solo elsewhere silences the rest; the soloed one plays.
        let solo = [true, false, false];
        assert!(!silenced(&none, &solo, 0, 3));
        assert!(silenced(&none, &solo, 2, 3));
        // mute wins over its own solo.
        assert!(silenced(&[true, false, false], &solo, 0, 3));
        // a mix shorter than the song (a track added) counts the rest as untouched.
        assert!(!silenced(&[], &[], 2, 3));
    }

    #[test]
    fn six_strings_take_the_lane_colours_low_to_high() {
        assert_eq!(lane_color(0, 6), STR_E_LOW);
        assert_eq!(lane_color(5, 6), STR_E_HIGH);
        // a bass's E A D G are the guitar's.
        assert_eq!(lane_color(3, 4), STR_G);
    }
}
