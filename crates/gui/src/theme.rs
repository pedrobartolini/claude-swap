//! Colors, picked to follow the system's light or dark appearance.

use gpui::Hsla;
use gpui::Window;
use gpui::WindowAppearance;
use gpui::rgb;
use gpui::rgba;

#[derive(Clone, Copy)]
pub struct Theme {
  pub bg: Hsla,
  pub surface: Hsla,
  pub surface_hover: Hsla,
  pub border: Hsla,
  pub input_bg: Hsla,
  pub text: Hsla,
  pub muted: Hsla,
  pub accent: Hsla,
  pub accent_hover: Hsla,
  pub on_accent: Hsla,
  pub ok: Hsla,
  pub warn: Hsla,
  pub danger: Hsla,
  pub track: Hsla,
  pub scrim: Hsla,
  pub selection: Hsla,
}

impl Theme {
  pub fn of(window: &Window) -> Self {
    match window.appearance() {
      WindowAppearance::Dark | WindowAppearance::VibrantDark => Self::dark(),
      WindowAppearance::Light | WindowAppearance::VibrantLight => Self::light(),
    }
  }

  fn dark() -> Self {
    Self {
      bg: rgb(0x15161a).into(),
      surface: rgb(0x1e1f25).into(),
      surface_hover: rgb(0x25272e).into(),
      border: rgb(0x2f313a).into(),
      input_bg: rgb(0x111216).into(),
      text: rgb(0xe7e8ec).into(),
      muted: rgb(0x8e93a0).into(),
      accent: rgb(0x5b8cff).into(),
      accent_hover: rgb(0x739dff).into(),
      on_accent: rgb(0xffffff).into(),
      ok: rgb(0x3fb950).into(),
      warn: rgb(0xd29922).into(),
      danger: rgb(0xf85149).into(),
      track: rgb(0x2c2e36).into(),
      scrim: rgba(0x0000008c).into(),
      selection: rgba(0x5b8cff55).into(),
    }
  }

  fn light() -> Self {
    Self {
      bg: rgb(0xf4f5f7).into(),
      surface: rgb(0xffffff).into(),
      surface_hover: rgb(0xf6f7fa).into(),
      border: rgb(0xdcdfe6).into(),
      input_bg: rgb(0xffffff).into(),
      text: rgb(0x1b1d23).into(),
      muted: rgb(0x5f6573).into(),
      accent: rgb(0x2f62e9).into(),
      accent_hover: rgb(0x2453d4).into(),
      on_accent: rgb(0xffffff).into(),
      ok: rgb(0x1a7f37).into(),
      warn: rgb(0x9a6700).into(),
      danger: rgb(0xcf222e).into(),
      track: rgb(0xe5e7ed).into(),
      scrim: rgba(0x1b1d2366).into(),
      selection: rgba(0x2f62e944).into(),
    }
  }

  /// Color of a usage meter at `pct` percent used.
  pub fn usage(&self, pct: u16) -> Hsla {
    match pct {
      0..70 => self.accent,
      70..90 => self.warn,
      _ => self.danger,
    }
  }
}
