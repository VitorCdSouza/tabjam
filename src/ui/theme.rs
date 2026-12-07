//! Installs the redesign's fonts and style (`crate::theme`), with the system's symbol fonts as the last fallback.

use eframe::egui::{self, FontData, FontFamily};

// the system's file for a font, as fontconfig picks it.
#[cfg(not(windows))]
fn font_file(pattern: &str) -> Option<Vec<u8>> {
    let out = std::process::Command::new("fc-match").args(["-f", "%{file}", pattern]).output().ok()?;
    std::fs::read(String::from_utf8(out.stdout).ok()?.trim()).ok()
}

// Windows has no fontconfig: Segoe UI Symbol carries the signs, Segoe UI the rest.
#[cfg(windows)]
fn font_file(pattern: &str) -> Option<Vec<u8>> {
    let file = match pattern {
        "Noto Sans Symbols 2" => "seguisym.ttf",
        "Noto Sans" => "segoeui.ttf",
        _ => return None,
    };
    let windir = std::env::var_os("WINDIR").map(std::path::PathBuf::from).unwrap_or_else(|| "C:\\Windows".into());
    std::fs::read(windir.join("Fonts").join(file)).ok()
}

/// The redesign's fonts and style (`crate::theme`), with the system's symbol fonts last in every family for the
/// signs Barlow and JetBrains Mono lack (♩ ✓ ✗ ▸ ●).
pub fn install(ctx: &egui::Context) {
    crate::theme::install_fonts(ctx);
    for (name, pattern) in [("symbols", "Noto Sans Symbols 2"), ("symbols1", "Noto Sans Symbols"), ("sans", "Noto Sans")] {
        if let Some(data) = font_file(pattern) {
            ctx.add_font(egui::epaint::text::FontInsert::new(
                name,
                FontData::from_owned(data),
                vec![
                    egui::epaint::text::InsertFontFamily { family: FontFamily::Proportional, priority: egui::epaint::text::FontPriority::Lowest },
                    egui::epaint::text::InsertFontFamily { family: FontFamily::Monospace, priority: egui::epaint::text::FontPriority::Lowest },
                ],
            ));
        }
    }
    crate::theme::apply(ctx);
    ctx.all_styles_mut(|s| {
        s.interaction.tooltip_delay = 0.4;
        // scroll bars as octo-hub draws them: a thin faint line that widens and lightens under the pointer.
        s.spacing.scroll = egui::style::ScrollStyle::thin();
        s.spacing.scroll.floating = true;
    });
}
