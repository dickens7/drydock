//! Shared visual language for the desktop workspace. One palette, consistent hierarchy.
use drydock_manifest::ThemePreference;
use gpui_kit::assets::IconName;
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::{App, Div, Hsla, IntoElement, ParentElement, Styled, Window, div, px, rgb};

pub const EDITION: &str = "WORKSPACE 05.2";
pub const SIDEBAR_WIDTH: f32 = 208.0;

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
        c.background = color(0x121820, 0xf4f7f9);
        c.foreground = color(0xeaf0f6, 0x182731);
        c.secondary = color(0x1b2430, 0xffffff);
        c.secondary_foreground = c.foreground;
        c.secondary_hover = color(0x253341, 0xe9f0f3);
        c.secondary_active = color(0x2d3c49, 0xe0e9ee);
        c.border = color(0x2b3744, 0xdde5eb);
        c.muted = color(0x222e3b, 0xe8eef2);
        c.muted_foreground = color(0x9eafbf, 0x576c7b);
        c.primary = color(0x75dfbd, 0x087969);
        c.warning = color(0xf3c76b, 0x8a5500);
        c.warning_foreground = color(0x2a210c, 0xffffff);
        c.danger = color(0xf48490, 0xb02d40);
        c.danger_foreground = color(0x281118, 0xffffff);
        c.success = color(0x75dfbd, 0x087969);
        c.success_foreground = color(0x102c25, 0xffffff);
        c.primary_hover = color(0x92ebcf, 0x066759);
        c.primary_active = color(0x56c7a3, 0x05564b);
        c.primary_foreground = color(0x102c25, 0xffffff);
        c.accent = color(0x203a35, 0xdeeee9);
        c.accent_foreground = color(0x9aebd0, 0x076654);
        c.sidebar = color(0x0e141c, 0xeef3f6);
        c.sidebar_foreground = c.foreground;
        c.sidebar_border = c.border;
        c.sidebar_accent = c.accent;
        c.sidebar_accent_foreground = c.accent_foreground;
        c.sidebar_primary = c.primary;
        c.sidebar_primary_foreground = c.primary_foreground;
        c.popover = c.secondary;
        c.popover_foreground = c.foreground;
        c.input = c.border;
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
        c.scrollbar_thumb = c.border;
        c.scrollbar_thumb_hover = c.muted_foreground;
        theme.radius = px(7.0);
        theme.radius_lg = px(12.0);
        theme.font_size = px(14.0);
        theme.focus_ring = true;
    });
}

pub fn heading(title: impl Into<String>, subtitle: impl Into<String>, cx: &App) -> Div {
    v_flex()
        .gap_2()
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
        .p_5()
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

pub fn badge(label: impl Into<String>, tone: Hsla, cx: &App) -> Div {
    h_flex()
        .gap_2()
        .items_center()
        .px_2()
        .py_1()
        .rounded_md()
        .bg(cx.theme().background)
        .text_xs()
        .text_color(tone)
        .child(div().size(px(5.0)).rounded_full().bg(tone))
        .child(label.into())
}

pub fn empty(icon: IconName, title: &str, description: &str, cx: &App) -> impl IntoElement {
    v_flex()
        .w_full()
        .py_10()
        .px_6()
        .gap_3()
        .items_center()
        .child(
            h_flex()
                .size(px(56.0))
                .rounded_xl()
                .items_center()
                .justify_center()
                .bg(cx.theme().accent)
                .child(Icon::new(icon).large().text_color(cx.theme().primary)),
        )
        .child(div().text_lg().font_semibold().child(title.to_owned()))
        .child(
            div()
                .max_w(px(540.0))
                .text_center()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(description.to_owned()),
        )
}

pub fn library_columns(viewport_width: f32) -> u16 {
    let sidebar = if viewport_width < 1000.0 {
        180.0
    } else {
        SIDEBAR_WIDTH
    };
    let inset = if viewport_width < 1000.0 { 24.0 } else { 48.0 };
    (((viewport_width - sidebar - inset) / 290.0).floor() as u16).clamp(1, 4)
}

#[cfg(test)]
mod tests {
    use super::library_columns;
    #[test]
    fn columns_fit_the_content_area_and_are_bounded() {
        assert_eq!(library_columns(960.0), 2);
        assert_eq!(library_columns(1360.0), 3);
        assert_eq!(library_columns(1920.0), 4);
        assert_eq!(library_columns(600.0), 1);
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
