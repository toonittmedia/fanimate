//! Apply the brand themes (brand/tokens/tokens.json) to egui.

use eframe::egui::epaint::text::{FontTweak, HintingTarget, SmoothHinting};
use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Shadow, Stroke, Visuals,
};
use serde::{Deserialize, Serialize};

const TOKENS: &str = include_str!("../../../brand/tokens/tokens.json");
const INTER: &[u8] = include_bytes!("../../../brand/fonts/Inter-Variable.ttf");
const JETBRAINS_MONO: &[u8] = include_bytes!("../../../brand/fonts/JetBrainsMono-Regular.ttf");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    Night,
    Day,
    // last, so a theme this version no longer has (High Contrast was
    // removed) reads back from saved settings as the default
    #[default]
    #[serde(other)]
    StudioGrey,
}

impl Theme {
    pub const ALL: [Theme; 3] = [Self::Night, Self::Day, Self::StudioGrey];

    /// A stable name, for the command line.
    pub fn id(self) -> &'static str {
        self.token_key()
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.id() == id)
    }

    fn token_key(self) -> &'static str {
        match self {
            Self::Night => "night",
            Self::Day => "day",
            Self::StudioGrey => "studio-grey",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Night => "Fanimate Night",
            Self::Day => "Fanimate Day",
            Self::StudioGrey => "Studio Grey",
        }
    }
}

/// The theme's colours, read from the design tokens.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub pasteboard: Color32,
    pub bg: Color32,
    pub panel: Color32,
    pub raised: Color32,
    pub border: Color32,
    pub text: Color32,
    pub text_muted: Color32,
    pub accent: Color32,
    pub accent_strong: Color32,
    pub button: Color32,
    pub on_button: Color32,
    pub keyframe: Color32,
    /// Keys that move at a steady speed (blue), that hold then jump (red), that
    /// ease in, out or both (green) and that overshoot, bounce, spring or follow
    /// a custom curve (purple).
    pub keyframe_linear: Color32,
    pub keyframe_step: Color32,
    pub keyframe_ease: Color32,
    pub keyframe_curve: Color32,
    pub bone: Color32,
    /// Action blocks: the fill and edge of the first row and of the second
    /// (rows take them in turn), their names and their repeat counts.
    pub block_fill: [Color32; 2],
    pub block_edge: [Color32; 2],
    pub block_text: Color32,
    pub block_text_soft: Color32,
    pub success: Color32,
    pub error: Color32,
    pub onion_past: Color32,
    pub onion_future: Color32,
    pub dark: bool,
}

/// A layer label's colour, from the brand tokens.
pub fn label_color(label: fanimate_core::Label) -> Color32 {
    use fanimate_core::Label;
    static COLORS: std::sync::OnceLock<Vec<Color32>> = std::sync::OnceLock::new();
    let colors = COLORS.get_or_init(|| {
        let tokens: serde_json::Value = serde_json::from_str(TOKENS).expect("tokens.json is valid JSON");
        Label::ALL
            .iter()
            .map(|l| {
                hex(tokens["labels"][l.name().to_lowercase()]
                    .as_str()
                    .unwrap_or("#FF00FF"))
            })
            .collect()
    });
    let i = Label::ALL.iter().position(|l| *l == label).unwrap_or(0);
    colors[i]
}

fn hex(s: &str) -> Color32 {
    let h = s.trim_start_matches('#');
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).unwrap_or(0);
    Color32::from_rgb(byte(0), byte(2), byte(4))
}

impl Palette {
    /// The colour of a key by how it moves on: smooth keeps the keyframe
    /// amber, linear is blue, step is red, the three plain eases are green and
    /// the lively ones (overshoot, bounce, elastic) and custom curves are
    /// purple. Mixed keys stay amber.
    pub fn key_color(&self, interp: Option<fanimate_core::Interpolation>) -> Color32 {
        use fanimate_core::{Easing, Interpolation};
        match interp {
            Some(Interpolation::Linear) => self.keyframe_linear,
            Some(Interpolation::Step) => self.keyframe_step,
            Some(Interpolation::Ease(Easing::EaseIn | Easing::EaseOut | Easing::EaseInOut)) => {
                self.keyframe_ease
            }
            Some(Interpolation::Ease(_) | Interpolation::Bezier(_)) => self.keyframe_curve,
            _ => self.keyframe,
        }
    }

    pub fn of(theme: Theme) -> Self {
        let tokens: serde_json::Value = serde_json::from_str(TOKENS).expect("tokens.json is valid JSON");
        let t = &tokens["themes"][theme.token_key()];
        let c = |k: &str| hex(t[k].as_str().unwrap_or("#FF00FF"));
        Self {
            pasteboard: c("pasteboard"),
            bg: c("bg"),
            panel: c("panel"),
            raised: c("raised"),
            border: c("border"),
            text: c("text"),
            text_muted: c("text-muted"),
            accent: c("accent"),
            accent_strong: c("accent-strong"),
            button: c("button"),
            on_button: c("on-button"),
            keyframe: c("keyframe"),
            keyframe_linear: c("keyframe-linear"),
            keyframe_step: c("keyframe-step"),
            keyframe_ease: c("keyframe-ease"),
            keyframe_curve: c("keyframe-curve"),
            bone: c("bone"),
            block_fill: [c("block-a"), c("block-b")],
            block_edge: [c("block-a-edge"), c("block-b-edge")],
            block_text: c("block-text"),
            block_text_soft: c("block-text-soft"),
            success: c("success"),
            error: c("error"),
            onion_past: c("onion-past"),
            onion_future: c("onion-future"),
            dark: theme != Theme::Day,
        }
    }
}

/// Inter for all text, with egui's bundled fonts kept as fallbacks for
/// symbols and icons.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    // egui's defaults keep glyph shapes exact but look blurry at 100% scaling
    // (the 1366x768 laptops we design for): glyphs land on quarter pixels and
    // stems are never snapped sideways. Snap both to whole pixels instead.
    let crisp = FontTweak {
        subpixel_binning: Some(false),
        hinting_target: HintingTarget::Smooth(SmoothHinting {
            preserve_linear_metrics: false,
            ..Default::default()
        }),
        ..Default::default()
    };
    fonts.font_data.insert(
        "Inter".into(),
        std::sync::Arc::new(FontData::from_static(INTER).tweak(crisp.clone())),
    );
    if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
        family.insert(0, "Inter".into());
    }
    // Frame numbers: digits stay the same width, so a ruler or counter does not jitter.
    fonts.font_data.insert(
        "JetBrains Mono".into(),
        std::sync::Arc::new(FontData::from_static(JETBRAINS_MONO).tweak(crisp)),
    );
    if let Some(family) = fonts.families.get_mut(&FontFamily::Monospace) {
        family.insert(0, "JetBrains Mono".into());
    }
    ctx.set_fonts(fonts);
}

/// The monospace font (JetBrains Mono) for frame numbers and clocks.
pub fn mono(size: f32) -> egui::FontId {
    egui::FontId::new(size, FontFamily::Monospace)
}

pub fn apply(ctx: &egui::Context, theme: Theme) -> Palette {
    let p = Palette::of(theme);
    let mut v = if p.dark { Visuals::dark() } else { Visuals::light() };
    let radius = CornerRadius::same(4);

    v.override_text_color = Some(p.text);
    v.panel_fill = p.panel;
    v.window_fill = p.raised;
    v.window_stroke = Stroke::new(1.0, p.border);
    v.extreme_bg_color = p.bg;
    v.faint_bg_color = p.bg;
    v.code_bg_color = p.bg;
    v.hyperlink_color = p.accent_strong;
    v.selection.bg_fill = p.accent.gamma_multiply(0.45);
    v.selection.stroke = Stroke::new(1.0, p.accent_strong);
    v.window_corner_radius = CornerRadius::same(4);
    v.menu_corner_radius = CornerRadius::same(4);
    // flat: a 1 px border does the separating. Only popups that float over
    // the canvas (menus, tooltips) keep a faint shadow so they stay readable.
    v.window_shadow = Shadow::NONE;
    v.popup_shadow = Shadow {
        offset: [0, 2],
        blur: 6,
        spread: 0,
        color: Color32::from_black_alpha(if p.dark { 70 } else { 28 }),
    };
    v.warn_fg_color = p.keyframe;
    v.error_fg_color = p.error;

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.panel;
    w.noninteractive.weak_bg_fill = p.panel;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    w.noninteractive.corner_radius = radius;

    w.inactive.bg_fill = p.raised;
    w.inactive.weak_bg_fill = p.raised;
    w.inactive.bg_stroke = Stroke::NONE;
    w.inactive.fg_stroke = Stroke::new(1.0, p.text);
    w.inactive.corner_radius = radius;

    w.hovered.bg_fill = p.border;
    w.hovered.weak_bg_fill = p.border;
    w.hovered.bg_stroke = Stroke::new(1.0, p.accent);
    w.hovered.fg_stroke = Stroke::new(1.5, p.text);
    w.hovered.corner_radius = radius;

    w.active.bg_fill = p.accent;
    w.active.weak_bg_fill = p.accent;
    w.active.bg_stroke = Stroke::new(1.0, p.accent_strong);
    w.active.fg_stroke = Stroke::new(1.5, p.on_button);
    w.active.corner_radius = radius;
    // egui draws strong text (headings) in the pressed widget's text colour,
    // so in a light theme that colour cannot be the white of a button
    if !p.dark {
        w.active.bg_fill = p.accent.gamma_multiply(0.35);
        w.active.weak_bg_fill = w.active.bg_fill;
        w.active.fg_stroke = Stroke::new(1.5, p.text);
    }

    w.open.bg_fill = p.border;
    w.open.weak_bg_fill = p.border;
    w.open.fg_stroke = Stroke::new(1.0, p.text);
    w.open.corner_radius = radius;

    // the user's theme choice wins over the system's light/dark setting
    let egui_theme = if p.dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    };
    ctx.options_mut(|o| {
        o.theme_preference = egui_theme.into();
        // Ctrl+Plus, Ctrl+Minus and Ctrl+0 are Fanimate's own zoom commands
        // (canvas or timeline); egui must not also scale the whole interface
        o.zoom_with_keyboard = false;
    });
    ctx.set_visuals_of(egui_theme, v);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(6.0, 4.0);
        s.spacing.button_padding = egui::vec2(6.0, 3.0);
        s.spacing.menu_margin = egui::Margin::same(6);
        s.interaction.tooltip_delay = 0.4;
        // labels are interface text, not documents: no I-beam, no selection
        s.interaction.selectable_labels = false;
        s.interaction.multi_widget_text_select = false;
    });
    p
}

/// Style for every popup menu (menu bar and right-click menus). egui's own
/// menu style packs items at 2 px padding; desktop menus breathe more.
pub fn menu_style(style: &mut egui::Style) {
    egui::containers::menu::menu_style(style);
    style.spacing.button_padding = egui::vec2(10.0, 4.0);
    style.spacing.item_spacing.y = 1.0;
    style.spacing.menu_margin = egui::Margin::same(4);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_high_contrast_theme_reads_back_as_the_default() {
        let t: Theme = serde_json::from_str("\"HighContrast\"").unwrap();
        assert_eq!(t, Theme::StudioGrey);
        assert_eq!(serde_json::from_str::<Theme>("\"Night\"").unwrap(), Theme::Night);
        assert_eq!(Theme::from_id("high-contrast"), None);
    }

    #[test]
    fn the_key_kinds_have_their_own_colours() {
        use fanimate_core::{Bezier, Easing, Interpolation};
        for theme in Theme::ALL {
            let p = Palette::of(theme);
            let colour = |i| p.key_color(Some(i));
            // green for the three plain eases, purple for the lively ones and curves
            for e in [Easing::EaseIn, Easing::EaseOut, Easing::EaseInOut] {
                assert_eq!(colour(Interpolation::Ease(e)), p.keyframe_ease, "{theme:?}");
            }
            for e in [Easing::Overshoot, Easing::Bounce, Easing::Elastic] {
                assert_eq!(colour(Interpolation::Ease(e)), p.keyframe_curve, "{theme:?}");
            }
            assert_eq!(
                colour(Interpolation::Bezier(Bezier([250, 100, 750, 1000]))),
                p.keyframe_curve
            );
            // and no two families share a colour
            let family = [
                colour(Interpolation::Smooth),
                colour(Interpolation::Linear),
                colour(Interpolation::Step),
                p.keyframe_ease,
                p.keyframe_curve,
            ];
            for (i, a) in family.iter().enumerate() {
                for b in &family[i + 1..] {
                    assert_ne!(a, b, "{theme:?}");
                }
            }
        }
    }

    #[test]
    fn every_theme_has_every_colour() {
        for theme in Theme::ALL {
            let p = Palette::of(theme);
            for c in [
                p.keyframe,
                p.keyframe_linear,
                p.keyframe_step,
                p.keyframe_ease,
                p.keyframe_curve,
            ] {
                assert_ne!(c, Color32::from_rgb(0xFF, 0, 0xFF), "{theme:?}");
            }
        }
    }

    #[test]
    fn every_label_has_a_colour() {
        for label in fanimate_core::Label::ALL {
            assert_ne!(label_color(label), Color32::from_rgb(0xFF, 0, 0xFF), "{label:?}");
        }
    }
}
