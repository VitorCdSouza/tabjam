//! TabJam — tokens de design e tema egui.
//!
//! Gerado a partir do redesign (canvas "TabJam — redesign").
//! Testado com egui 0.38. Em versões antigas (< 0.31), `CornerRadius` se
//! chamava `Rounding` e os campos `*_corner_radius` eram `*_rounding`.
//!
//! Uso:
//! ```ignore
//! // uma vez, na criação do app (ex.: dentro de eframe::run_native)
//! theme::install_fonts(&cc.egui_ctx);
//! theme::apply(&cc.egui_ctx);
//! ```
//!
//! Fontes esperadas em `assets/fonts/` na raiz do crate (licença OFL, ver
//! `OFL-Barlow.txt` e `OFL-JetBrainsMono.txt`). Este arquivo deve ficar em
//! `src/theme.rs`; se mudar de lugar, ajuste os caminhos do `include_bytes!`.

// the full token set of the handoff, kept whole even where no screen uses a token yet.
#![allow(dead_code)]

use std::sync::Arc;

use egui::{
    Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow, Stroke,
    Style, TextStyle, Theme, Visuals, vec2,
};

// ---------------------------------------------------------------------------
// Cores
// ---------------------------------------------------------------------------

/// Paleta. Contraste indicado é sobre `BG_1`.
pub mod color {
    use egui::Color32;

    // Superfícies
    /// Área central, fundo da tablatura e da highway.
    pub const BG_0: Color32 = Color32::from_rgb(0x12, 0x11, 0x10);
    /// Barras (superior, transporte), painéis, sistema atual da tab.
    pub const BG_1: Color32 = Color32::from_rgb(0x1A, 0x18, 0x16);
    /// Controles, cartões, campo de busca.
    pub const BG_2: Color32 = Color32::from_rgb(0x23, 0x20, 0x1C);
    /// Hover, item selecionado.
    pub const BG_3: Color32 = Color32::from_rgb(0x2E, 0x2A, 0x25);
    /// Fundo atrás de recortes e do canvas (mais escuro que BG_0).
    pub const BG_DEEP: Color32 = Color32::from_rgb(0x0E, 0x0D, 0x0C);
    /// Popover/dropdown da busca.
    pub const BG_POPOVER: Color32 = Color32::from_rgb(0x1F, 0x1C, 0x19);

    /// Bordas, trilhos, separadores.
    pub const LINE: Color32 = Color32::from_rgb(0x3A, 0x35, 0x2E);
    /// Borda de popover, linhas (cordas) da tablatura.
    pub const LINE_STRONG: Color32 = Color32::from_rgb(0x4A, 0x44, 0x3B);
    /// Barras de compasso, hastes de ritmo.
    pub const LINE_BAR: Color32 = Color32::from_rgb(0x6A, 0x61, 0x55);
    /// Separador sutil (entre faixa da música e área central).
    pub const LINE_FAINT: Color32 = Color32::from_rgb(0x2A, 0x26, 0x22);

    // Texto
    /// Principal — 14.8:1.
    pub const TEXT_1: Color32 = Color32::from_rgb(0xF3, 0xEC, 0xDF);
    /// Secundário, rótulos — 7.9:1.
    pub const TEXT_2: Color32 = Color32::from_rgb(0xB8, 0xAC, 0x98);
    /// Dicas, atalhos, nº de compasso — 5.1:1.
    pub const TEXT_3: Color32 = Color32::from_rgb(0x93, 0x88, 0x78);
    /// Notas já tocadas no sistema atual.
    pub const TEXT_PLAYED: Color32 = Color32::from_rgb(0x8A, 0x7F, 0x70);
    /// Desabilitado.
    pub const TEXT_OFF: Color32 = Color32::from_rgb(0x5E, 0x56, 0x4B);

    // Função
    /// Latão: play, posição, seleção, valor — 9.1:1.
    pub const ACCENT: Color32 = Color32::from_rgb(0xE8, 0xB0, 0x4B);
    pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0xF2, 0xC0, 0x65);
    pub const ACCENT_PRESS: Color32 = Color32::from_rgb(0xC9, 0x92, 0x35);
    /// Texto e ícone sobre latão — 9.4:1.
    pub const ON_ACCENT: Color32 = Color32::from_rgb(0x1A, 0x12, 0x06);
    /// Modo de prática ligado: escuta, loop, esperar nota, metrônomo, contagem — 8.0:1.
    pub const PRACTICE: Color32 = Color32::from_rgb(0x6F, 0xB7, 0xE0);
    /// Acerto, conectado, salvo — 9.6:1.
    pub const HIT: Color32 = Color32::from_rgb(0x93, 0xCF, 0x6E);
    pub const ON_HIT: Color32 = Color32::from_rgb(0x10, 0x20, 0x0A);
    /// Erro, ação destrutiva — 5.8:1.
    pub const MISS: Color32 = Color32::from_rgb(0xF0, 0x6A, 0x4B);
    pub const ON_MISS: Color32 = Color32::from_rgb(0x2A, 0x0E, 0x06);
    /// Alterado, não salvo — 7.2:1.
    pub const WARN: Color32 = Color32::from_rgb(0xF0, 0x8C, 0x3C);
    /// Texto do aviso "alterado" (mais claro que WARN).
    pub const WARN_TEXT: Color32 = Color32::from_rgb(0xF5, 0xA8, 0x66);

    // Faixa de erro de rede
    pub const ALERT_BG: Color32 = Color32::from_rgb(0x2A, 0x17, 0x12);
    pub const ALERT_LINE: Color32 = Color32::from_rgb(0x5A, 0x2A, 0x1E);
    pub const ALERT_TEXT_2: Color32 = Color32::from_rgb(0xD8, 0xB9, 0xAE);

    // Transparências
    /// Fundo do botão de modo ligado (PRACTICE a 16%).
    pub const PRACTICE_TINT: Color32 = Color32::from_rgba_unmultiplied_const(0x6F, 0xB7, 0xE0, 41);
    /// Compasso atual na tablatura (ACCENT a 9%).
    pub const ACCENT_TINT: Color32 = Color32::from_rgba_unmultiplied_const(0xE8, 0xB0, 0x4B, 23);
    /// Halo do play (ACCENT a 14%).
    pub const ACCENT_HALO: Color32 = Color32::from_rgba_unmultiplied_const(0xE8, 0xB0, 0x4B, 36);
    /// Brilho do cursor de batida (ACCENT a 55%).
    pub const ACCENT_GLOW: Color32 = Color32::from_rgba_unmultiplied_const(0xE8, 0xB0, 0x4B, 140);
    /// Véu atrás da lista de busca.
    pub const SCRIM: Color32 = Color32::from_rgba_unmultiplied_const(0x08, 0x07, 0x06, 158);
    /// Sombra de popover.
    pub const SHADOW: Color32 = Color32::from_rgba_unmultiplied_const(0, 0, 0, 140);

    // Cordas (pistas da highway), da 6ª (E grave) à 1ª (e aguda)
    pub const STR_E_LOW: Color32 = Color32::from_rgb(0xF0, 0x5A, 0x5A);
    pub const STR_A: Color32 = Color32::from_rgb(0xF0, 0xD2, 0x4A);
    pub const STR_D: Color32 = Color32::from_rgb(0x5A, 0xA9, 0xF0);
    pub const STR_G: Color32 = Color32::from_rgb(0xF0, 0xA2, 0x4A);
    pub const STR_B: Color32 = Color32::from_rgb(0x7E, 0xD6, 0x7A);
    pub const STR_E_HIGH: Color32 = Color32::from_rgb(0xB4, 0x8C, 0xF0);

    /// Cores das pistas da esquerda para a direita: E A D G B e.
    pub const LANES: [Color32; 6] = [STR_E_LOW, STR_A, STR_D, STR_G, STR_B, STR_E_HIGH];
    /// Nomes das pistas da esquerda para a direita.
    pub const LANE_NAMES: [&str; 6] = ["E", "A", "D", "G", "B", "e"];

    /// Cor da corda pelo número da corda (1 = e aguda … 6 = E grave).
    pub fn string(n: u8) -> Color32 {
        match n {
            1 => STR_E_HIGH,
            2 => STR_B,
            3 => STR_G,
            4 => STR_D,
            5 => STR_A,
            _ => STR_E_LOW,
        }
    }

    /// Cor com alpha (0.0–1.0), para fundos de pista e realces.
    pub fn with_alpha(c: Color32, a: f32) -> Color32 {
        let a = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
        Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
    }

    /// Cor de um segmento do medidor de nível (16 segmentos).
    pub fn meter_segment(index: usize, lit: bool) -> Color32 {
        if !lit {
            BG_3
        } else if index >= 14 {
            MISS
        } else if index >= 11 {
            ACCENT
        } else {
            TEXT_1
        }
    }
}

// ---------------------------------------------------------------------------
// Espaço, raios, tamanhos, movimento
// ---------------------------------------------------------------------------

/// Espaçamento, base 4.
pub mod space {
    pub const S4: f32 = 4.0;
    pub const S8: f32 = 8.0;
    pub const S12: f32 = 12.0;
    pub const S16: f32 = 16.0;
    pub const S20: f32 = 20.0;
    pub const S24: f32 = 24.0;
    pub const S32: f32 = 32.0;
    pub const S48: f32 = 48.0;
}

/// Raios de canto (u8, como `CornerRadius::same`).
pub mod radius {
    /// Tags, kbd, marcador do seek.
    pub const XS: u8 = 5;
    /// Abas, células de preset.
    pub const SM: u8 = 8;
    /// Botões.
    pub const MD: u8 = 10;
    /// Botões de modo, cartões.
    pub const LG: u8 = 12;
    /// Painéis, popover, toasts.
    pub const XL: u8 = 14;
    /// Busca, play, switch.
    pub const PILL: u8 = 255;
}

/// Tamanhos fixos do layout e dos alvos de clique (px lógicos, janela 1080p).
pub mod size {
    // Alvos
    pub const TARGET_MIN: f32 = 44.0;
    pub const TARGET_TRANSPORT: f32 = 48.0;
    pub const PLAY: f32 = 80.0;
    pub const PEDAL_CHIP_H: f32 = 54.0;
    pub const SPEED_GROUP_H: f32 = 76.0;
    /// Botão "Som" no transporte.
    pub const SOUND_BUTTON_H: f32 = 76.0;
    /// Popover de som.
    pub const SOUND_POPOVER_W: f32 = 420.0;
    pub const SOUND_SOURCE_CARD_H: f32 = 76.0;
    pub const SOUND_PART_ROW_H: f32 = 38.0;
    pub const LISTEN_BUTTON_H: f32 = 70.0;
    pub const NOTE_BOX: [f32; 2] = [96.0, 70.0];
    pub const SWITCH: [f32; 2] = [56.0, 32.0];
    pub const SWITCH_SMALL: [f32; 2] = [48.0, 28.0];

    // Regiões
    pub const TOP_BAR_H: f32 = 72.0;
    pub const SONG_STRIP_H: f32 = 64.0;
    /// Fila de abas de músicas (só aparece com 2+ músicas abertas).
    pub const SONG_TABS_H: f32 = 44.0;
    /// Aba de música: altura, largura ideal e mínima antes de a fila rolar.
    pub const SONG_TAB_H: f32 = 40.0;
    pub const SONG_TAB_W: f32 = 252.0;
    pub const SONG_TAB_MIN_W: f32 = 120.0;
    pub const TRANSPORT_H: f32 = 140.0;
    pub const TRANSPORT_SEEK_ROW_H: f32 = 44.0;
    pub const PEDAL_PANEL_W: f32 = 440.0;
    pub const PEDAL_HEADER_H: f32 = 64.0;
    pub const PEDAL_FOOTER_H: f32 = 68.0;
    pub const BOTTOM_DOCK_H: f32 = 220.0;
    pub const SEARCH_W: f32 = 640.0;
    pub const SEARCH_H: f32 = 48.0;
    pub const SEARCH_DROPDOWN_W: f32 = 680.0;
    pub const RESULT_ROW_H: f32 = 72.0;

    // Tablatura
    pub const TAB_SYSTEM_H: f32 = 196.0;
    pub const TAB_SYSTEM_GAP: f32 = 20.0;
    pub const TAB_GUTTER_L: f32 = 52.0;
    pub const TAB_FIRST_LINE_Y: f32 = 44.0;
    pub const TAB_LINE_GAP: f32 = 22.0;
    pub const TAB_STEM_Y: f32 = 162.0;
    pub const TAB_BEAM_Y: f32 = 175.0;
    pub const TAB_CURSOR_W: f32 = 3.0;

    // Highway (palco de referência, centralizado na área central)
    pub const HW_STAGE: [f32; 2] = [1000.0, 720.0];
    pub const HW_HORIZON_Y: f32 = 40.0;
    pub const HW_HIT_Y: f32 = 600.0;
    pub const HW_HALF_W: f32 = 470.0;
    /// Força da perspectiva: escala(z) = 1 / (1 + D·z), z de 0 (linha) a 1 (horizonte).
    pub const HW_PERSPECTIVE_D: f32 = 3.2;
    pub const HW_NOTE_H: f32 = 44.0;
    pub const HW_TARGET_H: f32 = 44.0;
}

/// Durações em segundos.
pub mod motion {
    /// Hover e pressionado.
    pub const HOVER: f32 = 0.12;
    /// Abrir painel lateral, lista de busca, popover (ease-out).
    pub const OPEN: f32 = 0.18;
    /// Flash da pista no acerto.
    pub const HIT_FLASH: f32 = 0.25;
    /// Contagem antes do Highway.
    pub const COUNT_IN: f32 = 5.0;
}

// ---------------------------------------------------------------------------
// Fontes
// ---------------------------------------------------------------------------

/// Nomes das famílias registradas em `install_fonts`.
pub mod family {
    pub const UI: &str = "barlow-medium";
    pub const UI_SEMIBOLD: &str = "barlow-semibold";
    pub const UI_BOLD: &str = "barlow-bold";
    pub const DISPLAY: &str = "barlow-condensed-bold";
    pub const DISPLAY_SEMIBOLD: &str = "barlow-condensed-semibold";
    pub const MONO: &str = "jetbrains-mono-medium";
    pub const MONO_BOLD: &str = "jetbrains-mono-bold";
}

/// Construtores de `FontId` por peso.
pub mod font {
    use egui::{FontFamily, FontId};

    fn named(name: &'static str, size: f32) -> FontId {
        FontId::new(size, FontFamily::Name(name.into()))
    }
    pub fn ui(size: f32) -> FontId {
        named(super::family::UI, size)
    }
    pub fn ui_semibold(size: f32) -> FontId {
        named(super::family::UI_SEMIBOLD, size)
    }
    pub fn ui_bold(size: f32) -> FontId {
        named(super::family::UI_BOLD, size)
    }
    pub fn display(size: f32) -> FontId {
        named(super::family::DISPLAY, size)
    }
    pub fn display_semibold(size: f32) -> FontId {
        named(super::family::DISPLAY_SEMIBOLD, size)
    }
    pub fn mono(size: f32) -> FontId {
        named(super::family::MONO, size)
    }
    pub fn mono_bold(size: f32) -> FontId {
        named(super::family::MONO_BOLD, size)
    }
}

/// Escala tipográfica. Nada abaixo de 12 px.
pub mod text {
    use egui::FontId;

    use super::font;

    /// Preset tocando ("1A"), número da contagem usa `count_in()`.
    pub fn display_xl() -> FontId {
        font::display(72.0)
    }
    /// Pontos, acertos, erros, sequência, multiplicador.
    pub fn display_l() -> FontId {
        font::display(44.0)
    }
    /// Velocidade "75%", julgamento "Perfeito".
    pub fn number() -> FontId {
        font::display(36.0)
    }
    /// Número da contagem antes do Highway.
    pub fn count_in() -> FontId {
        font::display(150.0)
    }
    /// Nome do preset no chip da barra, nome de acorde.
    pub fn chip_value() -> FontId {
        font::display(24.0)
    }
    /// Estados vazios ("Nenhuma música aberta").
    pub fn title() -> FontId {
        font::ui_semibold(22.0)
    }
    /// Título da música, cabeçalho de painel.
    pub fn heading() -> FontId {
        font::ui_semibold(20.0)
    }
    /// Texto de botões, abas, vista.
    pub fn control() -> FontId {
        font::ui_semibold(17.0)
    }
    /// Texto corrido.
    pub fn body() -> FontId {
        font::ui(16.0)
    }
    /// Rótulos secundários ("Entrada 1 · canal L").
    pub fn label() -> FontId {
        font::ui(14.0)
    }
    /// Legenda sob botões de modo.
    pub fn caption() -> FontId {
        font::ui(13.0)
    }
    /// Rótulo em caixa alta ("VELOCIDADE"). Desenhe com `.to_uppercase()`;
    /// egui não tem letter-spacing, então use a versão condensada semibold.
    pub fn overline() -> FontId {
        font::display_semibold(12.0)
    }
    /// Trastes na tablatura.
    pub fn tab_fret() -> FontId {
        font::mono_bold(19.0)
    }
    /// Notas tocada/esperada ("C4").
    pub fn note() -> FontId {
        font::mono_bold(30.0)
    }
    /// Tempos, bpm, valores de slider.
    pub fn time() -> FontId {
        font::mono(15.0)
    }
    /// Atalhos (kbd), nº de compasso.
    pub fn kbd() -> FontId {
        font::mono(12.0)
    }
}

const BARLOW_MEDIUM: &[u8] = include_bytes!("../assets/fonts/Barlow-Medium.ttf");
const BARLOW_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Barlow-SemiBold.ttf");
const BARLOW_BOLD: &[u8] = include_bytes!("../assets/fonts/Barlow-Bold.ttf");
const BARLOW_COND_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/BarlowCondensed-SemiBold.ttf");
const BARLOW_COND_BOLD: &[u8] = include_bytes!("../assets/fonts/BarlowCondensed-Bold.ttf");
const JBMONO_MEDIUM: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Medium.ttf");
const JBMONO_BOLD: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Bold.ttf");

/// Registra Barlow, Barlow Condensed e JetBrains Mono.
///
/// Mantém as fontes padrão do egui como reserva, para símbolos como ♩ ✓ ✗ · ↑ ↓.
/// `Proportional` passa a ser Barlow Medium; `Monospace`, JetBrains Mono Medium.
pub fn install_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();

    let faces: [(&str, &'static [u8]); 7] = [
        (family::UI, BARLOW_MEDIUM),
        (family::UI_SEMIBOLD, BARLOW_SEMIBOLD),
        (family::UI_BOLD, BARLOW_BOLD),
        (family::DISPLAY, BARLOW_COND_BOLD),
        (family::DISPLAY_SEMIBOLD, BARLOW_COND_SEMIBOLD),
        (family::MONO, JBMONO_MEDIUM),
        (family::MONO_BOLD, JBMONO_BOLD),
    ];
    for (name, bytes) in faces {
        fonts
            .font_data
            .insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
    }

    let default_prop = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let default_mono = fonts
        .families
        .get(&FontFamily::Monospace)
        .cloned()
        .unwrap_or_default();

    // Famílias nomeadas: a fonte própria primeiro, depois as reservas padrão.
    for (name, _) in faces {
        let fallback = if name.starts_with("jetbrains") {
            &default_mono
        } else {
            &default_prop
        };
        let mut list = vec![name.to_owned()];
        list.extend(fallback.iter().cloned());
        fonts.families.insert(FontFamily::Name(name.into()), list);
    }

    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, family::UI.to_owned());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .insert(0, family::MONO.to_owned());

    ctx.set_fonts(fonts);
}

// ---------------------------------------------------------------------------
// Estilo egui
// ---------------------------------------------------------------------------

/// Aplica o tema escuro do TabJam a todos os widgets padrão do egui.
///
/// Força o tema escuro (o app não tem tema claro).
pub fn apply(ctx: &Context) {
    ctx.set_theme(Theme::Dark);
    ctx.all_styles_mut(style);
}

/// Monta o `Style`. Separado de `apply` para usar em testes ou num `Ui` isolado.
pub fn style(s: &mut Style) {
    use egui::FontFamily::{Monospace, Proportional};

    s.text_styles = [
        (TextStyle::Small, FontId::new(13.0, Proportional)),
        (TextStyle::Body, FontId::new(16.0, Proportional)),
        (TextStyle::Button, font::ui_semibold(17.0)),
        (TextStyle::Heading, font::ui_semibold(22.0)),
        (TextStyle::Monospace, FontId::new(15.0, Monospace)),
        (TextStyle::Name("overline".into()), text::overline()),
        (TextStyle::Name("label".into()), text::label()),
        (TextStyle::Name("tab".into()), text::tab_fret()),
        (TextStyle::Name("note".into()), text::note()),
        (TextStyle::Name("number".into()), text::number()),
        (TextStyle::Name("display_l".into()), text::display_l()),
        (TextStyle::Name("display_xl".into()), text::display_xl()),
    ]
    .into();

    s.animation_time = motion::HOVER;

    let sp = &mut s.spacing;
    sp.item_spacing = vec2(space::S8, space::S8);
    sp.button_padding = vec2(space::S16, space::S8);
    sp.interact_size = vec2(size::TARGET_MIN, size::TARGET_MIN);
    sp.window_margin = Margin::same(16);
    sp.menu_margin = Margin::same(4);
    sp.indent = space::S20;
    sp.slider_width = 220.0;
    sp.slider_rail_height = 6.0;
    sp.combo_width = 220.0;
    sp.combo_height = 300.0;
    sp.text_edit_width = 280.0;
    sp.icon_width = 20.0;
    sp.icon_width_inner = 10.0;
    sp.icon_spacing = space::S8;
    sp.tooltip_width = 360.0;
    sp.menu_width = 260.0;

    s.visuals = visuals();
}

/// `Visuals` do tema escuro.
pub fn visuals() -> Visuals {
    use color::*;

    let mut v = Visuals::dark();
    v.dark_mode = true;
    v.override_text_color = None;
    v.weak_text_color = Some(TEXT_2);

    v.panel_fill = BG_1;
    v.window_fill = BG_POPOVER;
    v.window_stroke = Stroke::new(1.0, LINE_STRONG);
    v.window_corner_radius = CornerRadius::same(radius::XL);
    v.menu_corner_radius = CornerRadius::same(radius::LG);
    let shadow = Shadow {
        offset: [0, 14],
        blur: 36,
        spread: 0,
        color: SHADOW,
    };
    v.window_shadow = shadow;
    v.popup_shadow = shadow;

    v.faint_bg_color = BG_1;
    v.extreme_bg_color = BG_0;
    v.text_edit_bg_color = Some(BG_2);
    v.code.bg_color = BG_2;

    v.hyperlink_color = PRACTICE;
    v.warn_fg_color = WARN;
    v.error_fg_color = MISS;

    v.selection.bg_fill = with_alpha(ACCENT, 0.22);
    v.selection.stroke = Stroke::new(1.0, TEXT_1);
    v.text_cursor.stroke = Stroke::new(2.0, ACCENT);

    v.slider_trailing_fill = true;
    v.handle_shape = egui::style::HandleShape::Circle;
    v.grid.striped = false;
    v.table.striped = false;
    v.button_frame = true;
    v.collapsing_header_frame = false;
    v.indent_has_left_vline = false;
    v.disabled_alpha = 0.5;

    let md = CornerRadius::same(radius::MD);
    let w = &mut v.widgets;

    // Rótulos, separadores, molduras sem interação.
    w.noninteractive.bg_fill = BG_1;
    w.noninteractive.weak_bg_fill = BG_1;
    w.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_1);
    w.noninteractive.corner_radius = md;
    w.noninteractive.expansion = 0.0;

    // Normal.
    w.inactive.bg_fill = BG_2;
    w.inactive.weak_bg_fill = BG_2;
    w.inactive.bg_stroke = Stroke::new(1.0, LINE);
    w.inactive.fg_stroke = Stroke::new(1.5, TEXT_1);
    w.inactive.corner_radius = md;
    w.inactive.expansion = 0.0;

    // Hover.
    w.hovered.bg_fill = BG_3;
    w.hovered.weak_bg_fill = BG_3;
    w.hovered.bg_stroke = Stroke::new(1.0, LINE_STRONG);
    w.hovered.fg_stroke = Stroke::new(1.5, TEXT_1);
    w.hovered.corner_radius = md;
    w.hovered.expansion = 0.0;

    // Pressionado / arrastando.
    w.active.bg_fill = LINE;
    w.active.weak_bg_fill = LINE;
    w.active.bg_stroke = Stroke::new(1.0, LINE_BAR);
    w.active.fg_stroke = Stroke::new(2.0, TEXT_1);
    w.active.corner_radius = md;
    w.active.expansion = 0.0;

    // Combo ou menu aberto.
    w.open.bg_fill = BG_2;
    w.open.weak_bg_fill = BG_2;
    w.open.bg_stroke = Stroke::new(2.0, ACCENT);
    w.open.fg_stroke = Stroke::new(1.5, TEXT_1);
    w.open.corner_radius = md;
    w.open.expansion = 0.0;

    v
}

// ---------------------------------------------------------------------------
// Highway: projeção usada no mockup
// ---------------------------------------------------------------------------

/// Projeção da highway, em coordenadas do palco (`size::HW_STAGE`).
///
/// `z` vai de 0.0 (linha de acerto) a 1.0 (horizonte). Valores negativos
/// ficam abaixo da linha. Some o canto superior esquerdo do palco ao resultado.
pub mod highway {
    use super::size::{HW_HALF_W, HW_HIT_Y, HW_HORIZON_Y, HW_PERSPECTIVE_D, HW_STAGE};

    /// Escala da perspectiva em `z` (1.0 na linha).
    pub fn scale(z: f32) -> f32 {
        1.0 / (1.0 + HW_PERSPECTIVE_D * z)
    }

    fn normalized(z: f32) -> f32 {
        let s1 = scale(1.0);
        (scale(z) - s1) / (1.0 - s1)
    }

    /// Y no palco.
    pub fn y(z: f32) -> f32 {
        HW_HORIZON_Y + (HW_HIT_Y - HW_HORIZON_Y) * normalized(z)
    }

    /// Meia largura do piso em `z`.
    pub fn half_width(z: f32) -> f32 {
        HW_HALF_W * scale(z)
    }

    /// X da borda `b` (0..=6) entre pistas.
    pub fn lane_edge_x(b: usize, z: f32) -> f32 {
        HW_STAGE[0] / 2.0 + (-1.0 + b as f32 / 3.0) * half_width(z)
    }

    /// X do centro da pista `lane` (0 = E grave … 5 = e aguda).
    pub fn lane_center_x(lane: usize, z: f32) -> f32 {
        HW_STAGE[0] / 2.0 + (-1.0 + (2 * lane + 1) as f32 / 6.0) * half_width(z)
    }

    /// Largura de nota (78% da pista).
    pub fn note_width(z: f32) -> f32 {
        2.0 * half_width(z) / 6.0 * 0.78
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_builds() {
        let mut s = Style::default();
        style(&mut s);
        assert_eq!(s.spacing.interact_size.y, size::TARGET_MIN);
        assert!(s.visuals.dark_mode);
    }

    #[test]
    fn fonts_install() {
        let ctx = Context::default();
        install_fonts(&ctx);
        apply(&ctx);
    }

    #[test]
    fn highway_projection_ends() {
        assert!((highway::y(0.0) - size::HW_HIT_Y).abs() < 0.01);
        assert!((highway::y(1.0) - size::HW_HORIZON_Y).abs() < 0.01);
    }
}
