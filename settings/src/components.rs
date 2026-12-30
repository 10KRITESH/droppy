//! Reusable stateless layout components for droppy-settings.
use crate::{h_flex, v_flex};
use gpui_kit::{component::ActiveTheme, prelude::*, *};

/// A label and trailing control share the row inset and minimum height.
/// Extra description lines grow the row, never the control.
pub(crate) fn form_row() -> Div {
    h_flex()
        .justify_between()
        .min_h_12()
        .px_4()
        .py_2p5()
        .gap_4()
}

/// An additional outside pixel keeps keyboard focus visible even when the
/// selected border already uses the accent. It never changes the hit area.
pub(crate) fn focus_ring(style: StyleRefinement, ring: Hsla) -> StyleRefinement {
    style.border_color(ring).shadow(vec![
        BoxShadow::new(px(0.), px(0.), ring).spread_radius(px(crate::theme::HAIRLINE_PX)),
    ])
}

/// Shared shell for the application's multi-part, mutually exclusive choices.
/// Callers own the content, size, group navigation and actual choice.
pub(crate) fn choice(
    content: Div,
    id: impl Into<ElementId>,
    name: &'static str,
    selected: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    content
        .id(id)
        .tab_index(0)
        .role(Role::Button)
        .aria_label(name)
        .aria_toggled(selected.into())
        .rounded(theme.radius)
        .border_1()
        .border_color(if selected {
            theme.primary
        } else {
            theme.border
        })
        .bg(if selected {
            theme.accent
        } else {
            theme.group_box
        })
        .hover(|s| s.bg(theme.secondary_hover).text_color(theme.foreground))
        .active(|s| s.bg(theme.secondary_active))
        .focus_visible(|s| focus_ring(s, theme.ring))
}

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
