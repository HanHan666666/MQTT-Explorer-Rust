//! Pointer states for buttons whose colors are set by the workspace.

use gpui_kit::{
    App, ElementId, Hsla, Styled as _,
    component::button::{Button, ButtonCustomVariant, ButtonVariants as _},
    rgb, transparent_black,
};

pub(super) const TEAL: u32 = 0x335c67;

pub(super) struct ButtonPalette {
    fill: Hsla,
    hover: Hsla,
    pressed: Hsla,
    ink: Hsla,
}

impl ButtonPalette {
    pub(super) fn teal() -> Self {
        Self {
            fill: rgb(TEAL).into(),
            // The classic contained action darkens the light theme's primary color on hover.
            hover: rgb(0x234048).into(),
            pressed: rgb(0x20383f).into(),
            ink: rgb(0xffffff).into(),
        }
    }

    pub(super) fn amber() -> Self {
        Self {
            fill: rgb(0xffc107).into(),
            hover: rgb(0xffa000).into(),
            pressed: rgb(0xe99000).into(),
            ink: rgb(0x222222).into(),
        }
    }

    /// Shade the existing surface toward its ink so the feedback also works in dark mode.
    pub(super) fn surface(fill: impl Into<Hsla>, ink: impl Into<Hsla>) -> Self {
        let fill = fill.into();
        let ink = ink.into();
        Self {
            fill,
            hover: fill.blend(ink.opacity(0.09)),
            pressed: fill.blend(ink.opacity(0.17)),
            ink,
        }
    }

    pub(super) fn overlay(ink: impl Into<Hsla>) -> Self {
        let ink = ink.into();
        Self {
            fill: transparent_black(),
            hover: ink.opacity(0.12),
            pressed: ink.opacity(0.20),
            ink,
        }
    }

    pub(super) fn button(self, id: impl Into<ElementId>, cx: &App) -> Button {
        self.apply(Button::new(id), cx)
    }

    pub(super) fn apply(self, button: Button, cx: &App) -> Button {
        // A base color override alone leaves the kit's default hover and press
        // colors in place. Supply both states while keeping our solid idle fill.
        button
            .custom(
                ButtonCustomVariant::new(cx)
                    .color(self.fill)
                    .foreground(self.ink)
                    .hover(self.hover)
                    .active(self.pressed),
            )
            .bg(self.fill)
            .text_color(self.ink)
    }
}
