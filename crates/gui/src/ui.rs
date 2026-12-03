//! Small building blocks: buttons, badges, usage meters, modal cards.

use claude_swap_core::Window as UsageWindow;
use claude_swap_core::format;
use gpui::Div;
use gpui::ElementId;
use gpui::FontWeight;
use gpui::Hsla;
use gpui::Pixels;
use gpui::SharedString;
use gpui::Stateful;
use gpui::div;
use gpui::prelude::*;
use gpui::px;
use gpui::relative;
use gpui::transparent_black;

use crate::theme::Theme;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
  Primary,
  Secondary,
  Danger,
  Ghost,
}

/// A button. Attach `on_click` only when `enabled`.
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, kind: ButtonKind, enabled: bool, t: &Theme) -> Stateful<Div> {
  let (bg, hover, fg, border) = match kind {
    ButtonKind::Primary => (t.accent, t.accent_hover, t.on_accent, t.accent),
    ButtonKind::Danger => (t.danger, t.danger.opacity(0.85), t.on_accent, t.danger),
    ButtonKind::Secondary => (t.surface, t.surface_hover, t.text, t.border),
    ButtonKind::Ghost => (transparent_black(), t.surface_hover, t.muted, transparent_black()),
  };
  let base = div()
    .id(id)
    .flex()
    .flex_none()
    .items_center()
    .justify_center()
    .h(px(30.))
    .px_3()
    .rounded_md()
    .border_1()
    .border_color(border)
    .bg(bg)
    .text_color(fg)
    .text_sm()
    .font_weight(FontWeight::MEDIUM)
    .whitespace_nowrap()
    .child(label.into());
  if enabled { base.cursor_pointer().hover(move |s| s.bg(hover)) } else { base.opacity(0.45) }
}

/// A short tinted label.
pub fn badge(text: impl Into<SharedString>, color: Hsla) -> Div {
  div().flex_none().px(px(6.)).py(px(1.)).rounded_sm().bg(color.opacity(0.14)).text_color(color).text_xs().font_weight(FontWeight::SEMIBOLD).whitespace_nowrap().child(text.into())
}

pub fn dot(color: Hsla) -> Div {
  div().flex_none().size(px(8.)).rounded_full().bg(color)
}

/// A line of secondary text in the given color.
pub fn note(text: impl Into<SharedString>, color: Hsla) -> Div {
  div().text_xs().text_color(color).child(text.into())
}

/// Percent used of one usage window, as a bar with the reset time below.
/// `loading`: no answer yet, as opposed to no data.
pub fn meter(label: impl Into<SharedString>, window: Option<&UsageWindow>, loading: bool, t: &Theme) -> Div {
  let pct = window.map(|w| w.pct);
  let value: SharedString = match (pct, loading) {
    (Some(p), _) => format!("{p}%").into(),
    (None, true) => "…".into(),
    (None, false) => "—".into(),
  };
  let reset = window.and_then(|w| w.resets_at.as_deref()).map(|iso| format!("resets {}", format::format_reset(iso))).unwrap_or_default();
  let filled = pct.map_or(0., |p| f32::from(p.min(100)) / 100.);
  div()
    .flex()
    .flex_col()
    .gap_1()
    .flex_1()
    .min_w(px(96.))
    .child(
      div()
        .flex()
        .justify_between()
        .gap_2()
        .text_xs()
        .child(div().min_w_0().truncate().text_color(t.muted).child(label.into()))
        .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).text_color(t.text).child(value)),
    )
    .child(div().h(px(6.)).w_full().rounded_full().bg(t.track).overflow_hidden().child(div().h_full().w(relative(filled)).rounded_full().bg(t.usage(pct.unwrap_or(0)))))
    .child(div().h(px(14.)).text_xs().text_color(t.muted).child(reset))
}

/// The panel of a modal dialog, with its title.
pub fn modal_card(title: impl Into<SharedString>, width: Pixels, t: &Theme) -> Div {
  div()
    .flex()
    .flex_col()
    .gap_3()
    .w(width)
    .max_w(relative(0.92))
    .p_5()
    .rounded_xl()
    .border_1()
    .border_color(t.border)
    .bg(t.surface)
    .shadow_lg()
    .child(div().text_base().font_weight(FontWeight::BOLD).child(title.into()))
}

/// A numbered step of the login dialog.
pub fn step(n: u8, title: impl Into<SharedString>, t: &Theme) -> Div {
  div().flex().flex_col().gap_2().child(
    div()
      .flex()
      .items_center()
      .gap_2()
      .child(div().flex().flex_none().items_center().justify_center().size(px(20.)).rounded_full().bg(t.accent.opacity(0.15)).text_color(t.accent).text_xs().font_weight(FontWeight::BOLD).child(n.to_string()))
      .child(div().font_weight(FontWeight::SEMIBOLD).child(title.into())),
  )
}
