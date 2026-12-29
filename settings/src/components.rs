//! Reusable stateless layout components for droppy-settings.
use crate::v_flex;
use gpui_kit::{component::ActiveTheme, prelude::*, *};

#[derive(IntoElement)]
pub(crate) struct SurfaceGroup {
    children: Vec<AnyElement>,
}

impl SurfaceGroup {
    pub(crate) fn new() -> Self {
        Self {
            children: Vec::new(),
        }
    }
}

impl ParentElement for SurfaceGroup {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for SurfaceGroup {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .rounded(theme.radius)
            .bg(theme.group_box)
            .border_1()
            .border_color(theme.border)
            .children(self.children)
    }
}

#[derive(IntoElement)]
pub(crate) struct SectionHeader {
    text: SharedString,
}

impl SectionHeader {
    pub(crate) fn new(text: impl Into<SharedString>) -> Self {
        Self { text: text.into() }
    }
}

impl RenderOnce for SectionHeader {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().muted_foreground)
            .child(self.text)
    }
}
