//! Shared visual language for the desktop workspace. One palette, consistent hierarchy.
use drydock_manifest::ThemePreference;
use gpui_kit::assets::IconName;
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::{App, Div, Hsla, ParentElement, Styled, Window, div, px, rgb};

pub const EDITION: &str = "WORKSPACE 07";
pub const SIDEBAR_WIDTH: f32 = 212.0;

pub fn apply(preference: ThemePreference, window: &mut Window, cx: &mut App) {
    let dark = preference == ThemePreference::Dark;
    Theme::change(
        if dark { ThemeMode::Dark } else { ThemeMode::Light },
        Some(window),
        cx,
    );
    Theme::update(cx, |theme| {
        let color = |dark_hex, light_hex| Hsla::from(rgb(if dark { dark_hex } else { light_hex }));
        let c = &mut theme.colors;
        c.background = color(0x10151d, 0xf5f7fa);
        c.foreground = color(0xf3f6ff, 0x172039);
        c.secondary = color(0x1b202c, 0xffffff);
        c.secondary_foreground = c.foreground;
        c.secondary_hover = color(0x252e40, 0xedf2fd);
        c.secondary_active = color(0x303b53, 0xe0e9fa);
        c.border = color(0x30384a, 0xdfe5ef);
        c.muted = color(0x272e3f, 0xebeff7);
        c.muted_foreground = color(0xa5b1c7, 0x566682);
        c.primary = color(0x8db4ff, 0x2158cb);
        c.warning = color(0xffca74, 0x985509);
        c.warning_foreground = color(0x2a210c, 0xffffff);
        c.danger = color(0xff91a2, 0xba304c);
        c.danger_foreground = color(0x281118, 0xffffff);
        c.success = color(0x67dfb6, 0x067451);
        c.success_foreground = color(0x092d22, 0xffffff);
        c.primary_hover = color(0xaccaff, 0x174bcc);
        c.primary_active = color(0x749ffa, 0x143dae);
        c.primary_foreground = color(0x0e2046, 0xffffff);
        c.accent = color(0x243758, 0xe1ebff);
        c.accent_foreground = color(0xabcaff, 0x1d4abd);
        c.sidebar = color(0x151924, 0xffffff);
        c.sidebar_foreground = c.foreground;
        c.sidebar_border = color(0x292e3b, 0xdce1ea);
        c.sidebar_accent = c.accent;
        c.sidebar_accent_foreground = c.accent_foreground;
        c.sidebar_primary = c.primary;
        c.sidebar_primary_foreground = c.primary_foreground;
        c.popover = c.secondary;
        c.popover_foreground = c.foreground;
        c.input = color(0x3b4457, 0xc9d1e0);
        c.ring = c.primary;
        c.caret = c.primary;
        c.progress_bar = c.primary;
        c.link = c.primary;
        c.link_hover = c.primary_hover;
        c.button = c.secondary;
        c.button_foreground = c.foreground;
        c.button_hover = c.secondary_hover;
        c.button_active = c.secondary_active;
        c.button_primary = c.primary;
        c.button_primary_hover = c.primary_hover;
        c.button_primary_active = c.primary_active;
        c.button_primary_foreground = c.primary_foreground;
        c.button_secondary = c.secondary;
        c.button_secondary_hover = c.secondary_hover;
        c.button_secondary_active = c.secondary_active;
        c.button_secondary_foreground = c.foreground;
        c.list = c.secondary;
        c.list_hover = c.secondary_hover;
        c.list_active = c.accent;
        c.list_active_border = c.primary;
        c.list_even = c.background;
        c.list_head = c.secondary;
        c.selection = c.accent;
        c.tab = c.background;
        c.tab_bar = c.background;
        c.tab_bar_segmented = c.secondary;
        c.tab_active = c.secondary;
        c.tab_active_foreground = c.primary;
        c.tab_foreground = c.muted_foreground;
        c.scrollbar_thumb = color(0x4c566d, 0xc4cddd);
        c.scrollbar_thumb_hover = c.muted_foreground;
        theme.radius = px(8.0);
        theme.radius_lg = px(12.0);
        theme.font_size = px(16.0);
        theme.focus_ring = true;
    });
}

pub fn heading(title: impl Into<String>, subtitle: impl Into<String>, cx: &App) -> Div {
    v_flex()
        .min_w_0()
        .gap_1()
        .child(div().text_2xl().font_bold().child(title.into()))
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(subtitle.into()),
        )
}

pub fn surface(cx: &App) -> Div {
    v_flex()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .p_4()
        .gap_4()
        .rounded_xl()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary)
}

pub fn section_label(label: impl Into<String>, cx: &App) -> Div {
    div()
        .text_xs()
        .font_semibold()
        .text_color(cx.theme().muted_foreground)
        .child(label.into())
}

pub fn wash(color: Hsla, alpha: f32) -> Hsla {
    Hsla { a: alpha, ..color }
}

pub fn badge(label: impl Into<String>, tone: Hsla, _cx: &App) -> Div {
    h_flex()
        .gap_1()
        .items_center()
        .flex_shrink_0()
        .px_2()
        .py_1()
        .rounded_md()
        .bg(wash(tone, 0.11))
        .text_xs()
        .font_medium()
        .text_color(tone)
        .child(label.into())
}

/// One toolbar treatment for filters and view choices across all workspaces.
pub fn segment(cx: &App) -> Div {
    h_flex()
        .items_center()
        .gap_1()
        .p(px(3.0))
        .rounded_lg()
        .bg(cx.theme().muted)
}

pub fn segment_button(
    id: &'static str,
    name: impl Into<String>,
    selected: bool,
    cx: &App,
) -> gpui_kit::component::button::Button {
    use gpui_kit::component::button::{Button, ButtonVariants};
    let b = Button::new(id)
        .ghost()
        .small()
        .label(name.into())
        .aria_selected(selected)
        .h(px(30.0));
    if selected {
        b.bg(cx.theme().secondary)
            .text_color(cx.theme().primary)
            .font_semibold()
    } else {
        b.text_color(cx.theme().muted_foreground)
    }
}

pub fn empty(icon: IconName, title: &str, description: &str, cx: &App) -> Div {
    v_flex()
        .w_full()
        .py_6()
        .px_4()
        .gap_2()
        .items_center()
        .child(
            h_flex()
                .size(px(52.0))
                .mb_2()
                .rounded_xl()
                .items_center()
                .justify_center()
                .bg(cx.theme().accent)
                .child(Icon::new(icon).large().text_color(cx.theme().primary)),
        )
        .child(div().text_lg().font_semibold().child(title.to_owned()))
        .child(
            div()
                .max_w(px(520.0))
                .text_center()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(description.to_owned()),
        )
}

pub const RAIL_WIDTH: f32 = 68.0;

pub fn library_columns(viewport_width: f32, rail: bool) -> u16 {
    let sidebar = if rail { RAIL_WIDTH } else { SIDEBAR_WIDTH };
    let inset = if viewport_width < 1000.0 { 32.0 } else { 56.0 };
    let available = (viewport_width - sidebar - inset).min(1420.0);
    ((available / 306.0).floor() as u16).clamp(1, 4)
}

#[cfg(test)]
mod tests {
    use super::library_columns;
    #[test]
    fn columns_fit_the_content_area_and_are_bounded() {
        assert_eq!(library_columns(800.0, true), 2);
        assert_eq!(library_columns(960.0, true), 2);
        assert_eq!(library_columns(1100.0, false), 2);
        assert_eq!(library_columns(1360.0, false), 3);
        assert_eq!(library_columns(1360.0, true), 4);
        assert_eq!(library_columns(1920.0, false), 4);
        assert_eq!(library_columns(600.0, true), 1);
    }
}
/// Reserve caption, modal title and padding in logical pixels, including high-DPI displays.
pub fn dialog_body_height(viewport_height: f32) -> f32 {
    (viewport_height - 132.0).clamp(120.0, 780.0)
}

#[cfg(test)]
mod viewport_tests {
    #[test]
    fn small_window_modal_leaves_room_for_header_and_padding() {
        for height in [480.0, 560.0, 640.0, 840.0, 1080.0] {
            assert!(super::dialog_body_height(height) + 132.0 <= height);
        }
    }
}
