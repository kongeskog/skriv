//! Dual Dark / Light Geist theme and semantic palette tokens for Skriv Desktop.

use gpui_kit::component::scroll::ScrollbarMode;
use gpui_kit::component::{Theme, ThemeMode, ThemeRegistry};
use gpui_kit::*;

const THEME_JSON: &str = include_str!("../assets/skriv-theme.json");

pub const FONT_FAMILY: &str = "Geist";
pub const MONO_FONT_FAMILY: &str = "Geist Mono";

pub const MIN_UI_SCALE: f32 = 0.8;
pub const MAX_UI_SCALE: f32 = 1.5;

pub fn clamp_scale(scale: f32) -> f32 {
    if !scale.is_finite() {
        return 1.0;
    }
    ((scale * 10.0).round() / 10.0).clamp(MIN_UI_SCALE, MAX_UI_SCALE)
}

pub fn apply_scale(scale: f32, window: &mut Window, cx: &mut App) {
    let s = clamp_scale(scale);
    window.set_rem_size(px(16.0 * s));
    let theme = Theme::global_mut(cx);
    theme.font_size = px(16.0 * s);
    theme.mono_font_size = px(13.0 * s);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemePreference {
    System,
    Dark,
    Light,
}

impl ThemePreference {
    pub fn from_meta(v: Option<&str>) -> Self {
        match v {
            Some("dark") => Self::Dark,
            Some("light") => Self::Light,
            _ => Self::System,
        }
    }

    pub fn as_meta(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::System => crate::i18n::tr_text("System"),
            Self::Dark => crate::i18n::tr_text("Dark"),
            Self::Light => crate::i18n::tr_text("Light"),
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::System => Self::Light,
            Self::Light => Self::Dark,
            Self::Dark => Self::System,
        }
    }

    pub fn resolve_dark(self, appearance: WindowAppearance) -> bool {
        match self {
            Self::Dark => true,
            Self::Light => false,
            Self::System => matches!(
                appearance,
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
        }
    }
}

const FONTS: [&[u8]; 5] = [
    include_bytes!("../assets/fonts/Geist-Regular.ttf"),
    include_bytes!("../assets/fonts/Geist-Medium.ttf"),
    include_bytes!("../assets/fonts/Geist-SemiBold.ttf"),
    include_bytes!("../assets/fonts/GeistMono-Regular.ttf"),
    include_bytes!("../assets/fonts/GeistMono-Medium.ttf"),
];

#[derive(Clone, Copy)]
pub struct PostPalette {
    pub bg_canvas: Hsla,
    pub bg_sidebar: Hsla,
    pub bg_surface: Hsla,
    pub bg_surface_hover: Hsla,
    pub bg_surface_selected: Hsla,
    pub bg_composer: Hsla,
    pub bg_bubble_in: Hsla,
    pub border_bubble_in: Hsla,
    pub bg_bubble_out: Hsla,
    pub border_bubble_out: Hsla,
    pub fg_bubble_out: Hsla,
    pub border_hairline: Hsla,
    pub border_strong: Hsla,
    pub fg_primary: Hsla,
    pub fg_secondary: Hsla,
    pub fg_muted: Hsla,
    pub accent_blue: Hsla,
    pub accent_green: Hsla,
    pub accent_amber: Hsla,
    pub accent_red: Hsla,
    pub overlay: Hsla,
    pub err_banner_bg: Hsla,
}

impl PostPalette {
    pub fn for_mode(dark: bool) -> Self {
        if dark {
            Self::dark()
        } else {
            Self::light()
        }
    }

    pub fn dark() -> Self {
        Self {
            bg_canvas: rgb(0x0A0A0A).into(),
            bg_sidebar: rgb(0x050505).into(),
            bg_surface: rgb(0x131313).into(),
            bg_surface_hover: rgb(0x1A1A1A).into(),
            bg_surface_selected: rgb(0x1E1E1E).into(),
            bg_composer: rgb(0x111111).into(),
            bg_bubble_in: rgb(0x161616).into(),
            border_bubble_in: rgb(0x282828).into(),
            bg_bubble_out: rgb(0x10253F).into(),
            border_bubble_out: rgb(0x1F4470).into(),
            fg_bubble_out: rgb(0xF3F6FA).into(),
            border_hairline: rgb(0x222222).into(),
            border_strong: rgb(0x383838).into(),
            fg_primary: rgb(0xEDEDED).into(),
            fg_secondary: rgb(0xB4B4B4).into(),
            fg_muted: rgb(0x7E7E7E).into(),
            accent_blue: rgb(0x0070F3).into(),
            accent_green: rgb(0x30A46C).into(),
            accent_amber: rgb(0xF5A623).into(),
            accent_red: rgb(0xE5484D).into(),
            overlay: rgba(0x000000B8).into(),
            err_banner_bg: rgba(0xE5484D24).into(),
        }
    }

    pub fn light() -> Self {
        Self {
            bg_canvas: rgb(0xFFFFFF).into(),
            bg_sidebar: rgb(0xF7F7F9).into(),
            bg_surface: rgb(0xF3F3F6).into(),
            bg_surface_hover: rgb(0xECECF1).into(),
            bg_surface_selected: rgb(0xE6E6EC).into(),
            bg_composer: rgb(0xFAFAFC).into(),
            bg_bubble_in: rgb(0xF4F4F6).into(),
            border_bubble_in: rgb(0xDCDCE2).into(),
            bg_bubble_out: rgb(0xE8F1FD).into(),
            border_bubble_out: rgb(0xB8D4FA).into(),
            fg_bubble_out: rgb(0x0C1A2E).into(),
            border_hairline: rgb(0xE4E4E7).into(),
            border_strong: rgb(0xC8C8D0).into(),
            fg_primary: rgb(0x111111).into(),
            fg_secondary: rgb(0x3F3F46).into(),
            fg_muted: rgb(0x71717A).into(),
            accent_blue: rgb(0x0066E0).into(),
            accent_green: rgb(0x15803D).into(),
            accent_amber: rgb(0xD97706).into(),
            accent_red: rgb(0xDC2626).into(),
            overlay: rgba(0x00000066).into(),
            err_banner_bg: rgba(0xDC262618).into(),
        }
    }
}

pub fn install(dark: bool, cx: &mut App) {
    let fonts = FONTS
        .iter()
        .map(|f| std::borrow::Cow::Borrowed(*f))
        .collect();
    if let Err(err) = cx.text_system().add_fonts(fonts) {
        log::warn!("failed to load bundled fonts: {err:#}");
    }

    let registry = ThemeRegistry::global_mut(cx);
    if let Err(err) = registry.load_themes_from_str(THEME_JSON) {
        log::error!("failed to load Skriv themes: {err:#}");
    }
    let dark_theme = registry.themes().get("Skriv Dark").cloned();
    let light_theme = registry.themes().get("Skriv Light").cloned();
    Theme::update(cx, |theme| {
        theme.font_family = FONT_FAMILY.into();
        theme.mono_font_family = MONO_FONT_FAMILY.into();
        theme.scrollbar_mode = ScrollbarMode::Always;
        if let Some(d) = dark_theme {
            theme.dark_theme = d;
        }
        if let Some(l) = light_theme {
            theme.light_theme = l;
        }
    });
    apply_mode(dark, None, cx);
}

pub fn apply_mode(dark: bool, window: Option<&mut Window>, cx: &mut App) {
    let (prev_font_size, prev_mono_font_size) = {
        let t = Theme::global(cx);
        (t.font_size, t.mono_font_size)
    };
    let mode = if dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    Theme::change(mode, window, cx);
    let theme = Theme::global_mut(cx);
    theme.font_family = FONT_FAMILY.into();
    theme.mono_font_family = MONO_FONT_FAMILY.into();
    theme.font_size = prev_font_size;
    theme.mono_font_size = prev_mono_font_size;
    theme.scrollbar_mode = ScrollbarMode::Always;
    theme.tokens = theme.colors.into();
}
