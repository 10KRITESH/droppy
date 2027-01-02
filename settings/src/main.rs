//! Standalone settings process. Keep the GPUI dependency graph out of droppy.
mod appearance;
mod components;
#[path = "../../src/config.rs"]
mod config;
mod diagnostics;
mod pages;
mod persistence;
mod preview;
mod prompts;
mod providers;
mod subproc;
mod theme;
mod wallpaper;

mod log {
    pub fn line(message: &str) {
        eprintln!("{message}");
    }
}

use components::{SectionHeader, SurfaceGroup, choice, focus_ring, form_row};
use config::{
    Anchor, Appearance, AppearancePreset, CameraMode, Config, Density, EscapeMode, GlassTone,
    HorizontalAnchor, Material, PromptAttach, QuickPrompt, ScreenMode,
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme, Disableable, Icon, Selectable, Sizable, WindowExt,
        alert::Alert,
        button::*,
        input::{Input, InputEvent, InputState},
        kbd::Kbd,
        scroll::ScrollableElement,
        slider::{Slider, SliderEvent, SliderState},
        switch::Switch,
        tag::Tag,
    },
    prelude::*,
    *,
};
use preview::{IpcOutcome, OverlayStatus, Request, texture};
use std::{sync::Arc, time::Duration};

const MAX_UNDO: usize = 20;

actions!(
    droppy_settings,
    [
        FocusSearch,
        ApplySettings,
        UndoChange,
        RedoChange,
        ClearSearch
    ]
);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SliderId {
    Opacity = 0,
    Blur = 1,
    CornerRadius = 2,
    Shadow = 3,
    BorderOpacity = 4,
    Tint = 5,
    Sheen = 6,
    ComposerFill = 7,
    InnerBorderOpacity = 8,
    BorderWidth = 9,
    TopMargin = 10,
    PanelWidth = 11,
    MaxHeight = 12,
    FontScale = 13,
    AnimationSpeed = 14,
    CaptureDelay = 15,
    JpegQuality = 16,
    MaxImageWidth = 17,
    PermissionTimeout = 18,
    ColorTintStrength = 19,
    OpticalIntensity = 20,
}

const SLIDER_COUNT: usize = 21;
const ALL_SLIDERS: [SliderId; SLIDER_COUNT] = [
    SliderId::Opacity,
    SliderId::Blur,
    SliderId::CornerRadius,
    SliderId::Shadow,
    SliderId::BorderOpacity,
    SliderId::Tint,
    SliderId::Sheen,
    SliderId::ComposerFill,
    SliderId::InnerBorderOpacity,
    SliderId::BorderWidth,
    SliderId::TopMargin,
    SliderId::PanelWidth,
    SliderId::MaxHeight,
    SliderId::FontScale,
    SliderId::AnimationSpeed,
    SliderId::CaptureDelay,
    SliderId::JpegQuality,
    SliderId::MaxImageWidth,
    SliderId::PermissionTimeout,
    SliderId::ColorTintStrength,
    SliderId::OpticalIntensity,
];

impl SliderId {
    fn spec(self) -> (f32, f32, f32) {
        match self {
            SliderId::Opacity => (0., 100., 1.),
            SliderId::Blur => (0., 64., 1.),
            SliderId::CornerRadius => (
                config::MIN_CORNER_RADIUS as f32,
                config::MAX_CORNER_RADIUS as f32,
                1.,
            ),
            SliderId::Shadow => (0., 100., 1.),
            SliderId::BorderOpacity => (0., 100., 1.),
            SliderId::Tint => (0., 100., 1.),
            SliderId::ColorTintStrength => (0., 100., 1.),
            SliderId::Sheen => (0., 100., 1.),
            SliderId::OpticalIntensity => (0., 100., 1.),
            SliderId::ComposerFill => (0., 100., 1.),
            SliderId::InnerBorderOpacity => (0., 100., 1.),
            SliderId::BorderWidth => (
                config::MIN_BORDER_WIDTH as f32,
                config::MAX_BORDER_WIDTH as f32,
                1.,
            ),
            SliderId::TopMargin => (0., config::MAX_TOP_MARGIN as f32, 2.),
            SliderId::PanelWidth => (
                config::MIN_PANEL_WIDTH as f32,
                config::MAX_PANEL_WIDTH as f32,
                10.,
            ),
            SliderId::MaxHeight => (
                config::MIN_MAX_HEIGHT as f32,
                config::MAX_MAX_HEIGHT as f32,
                4.,
            ),
            SliderId::FontScale => (
                config::MIN_FONT_SCALE as f32,
                config::MAX_FONT_SCALE as f32,
                1.,
            ),
            SliderId::AnimationSpeed => (0., 200., 5.),
            SliderId::CaptureDelay => (0., 5000., 250.),
            SliderId::JpegQuality => (60., 95., 1.),
            SliderId::MaxImageWidth => (
                config::MIN_IMAGE_WIDTH as f32,
                config::MAX_IMAGE_WIDTH as f32,
                10.,
            ),
            SliderId::PermissionTimeout => (2., 30., 1.),
        }
    }

    pub(crate) fn unit(self) -> &'static str {
        match self {
            SliderId::Opacity
            | SliderId::Shadow
            | SliderId::BorderOpacity
            | SliderId::Tint
            | SliderId::ColorTintStrength
            | SliderId::Sheen
            | SliderId::OpticalIntensity
            | SliderId::ComposerFill
            | SliderId::InnerBorderOpacity
            | SliderId::FontScale
            | SliderId::AnimationSpeed
            | SliderId::JpegQuality => "%",
            SliderId::BorderWidth => "px",
            SliderId::Blur
            | SliderId::CornerRadius
            | SliderId::TopMargin
            | SliderId::PanelWidth
            | SliderId::MaxHeight
            | SliderId::MaxImageWidth => "px",
            SliderId::CaptureDelay => "ms",
            SliderId::PermissionTimeout => "min",
        }
    }

    pub(crate) fn format_value(self, value: f32) -> String {
        if self == SliderId::BorderWidth {
            format!("{:.1} px", value / 10.)
        } else {
            format!("{value:.0} {}", self.unit())
        }
    }

    pub(crate) fn default_value(self) -> f32 {
        let a = Appearance::default();
        let c = Config::default();
        match self {
            SliderId::Opacity => a.opacity as f32,
            SliderId::Blur => a.blur as f32,
            SliderId::CornerRadius => a.corner_radius as f32,
            SliderId::Shadow => a.shadow as f32,
            SliderId::BorderOpacity => a.border_opacity as f32,
            SliderId::Tint => a.tint as f32,
            SliderId::ColorTintStrength => a.color_tint_strength as f32,
            SliderId::Sheen => a.sheen as f32,
            SliderId::OpticalIntensity => a.optical_intensity as f32,
            SliderId::ComposerFill => a.composer_fill as f32,
            SliderId::InnerBorderOpacity => a.inner_border_opacity as f32,
            SliderId::BorderWidth => a.border_width as f32,
            SliderId::TopMargin => a.top_margin as f32,
            SliderId::PanelWidth => a.panel_width as f32,
            SliderId::MaxHeight => a.max_height as f32,
            SliderId::FontScale => a.font_scale as f32,
            SliderId::AnimationSpeed => a.animation_speed as f32,
            SliderId::CaptureDelay => c.capture_delay_ms as f32,
            SliderId::JpegQuality => c.jpeg_quality as f32,
            SliderId::MaxImageWidth => c.max_image_width as f32,
            SliderId::PermissionTimeout => c.permission_timeout_mins as f32,
        }
    }

    fn affects_preview(self) -> bool {
        matches!(
            self,
            SliderId::Opacity
                | SliderId::Blur
                | SliderId::CornerRadius
                | SliderId::Shadow
                | SliderId::BorderOpacity
                | SliderId::Tint
                | SliderId::ColorTintStrength
                | SliderId::Sheen
                | SliderId::OpticalIntensity
                | SliderId::ComposerFill
                | SliderId::InnerBorderOpacity
                | SliderId::BorderWidth
                | SliderId::PanelWidth
                | SliderId::MaxHeight
                | SliderId::FontScale
        )
    }

    fn read_from(self, cfg: &Config) -> f32 {
        let a = cfg.appearance.as_ref().cloned().unwrap_or_default();
        match self {
            SliderId::Opacity => a.opacity as f32,
            SliderId::Blur => a.blur as f32,
            SliderId::CornerRadius => a.corner_radius as f32,
            SliderId::Shadow => a.shadow as f32,
            SliderId::BorderOpacity => a.border_opacity as f32,
            SliderId::Tint => a.tint as f32,
            SliderId::ColorTintStrength => a.color_tint_strength as f32,
            SliderId::Sheen => a.sheen as f32,
            SliderId::OpticalIntensity => a.optical_intensity as f32,
            SliderId::ComposerFill => a.composer_fill as f32,
            SliderId::InnerBorderOpacity => a.inner_border_opacity as f32,
            SliderId::BorderWidth => a.border_width as f32,
            SliderId::TopMargin => (a.top_margin as f32).clamp(0., 80.),
            SliderId::PanelWidth => a.panel_width as f32,
            SliderId::MaxHeight => a.max_height as f32,
            SliderId::FontScale => a.font_scale as f32,
            SliderId::AnimationSpeed => a.animation_speed as f32,
            SliderId::CaptureDelay => cfg.capture_delay_ms as f32,
            SliderId::JpegQuality => cfg.jpeg_quality as f32,
            SliderId::MaxImageWidth => cfg.max_image_width as f32,
            SliderId::PermissionTimeout => cfg.permission_timeout_mins as f32,
        }
    }

    fn write_to(self, settings: &mut Settings, raw: f32) -> bool {
        let n = raw.round();
        let changed = (self.read_from(&settings.draft) - n).abs() >= 0.5;
        if !changed {
            return false;
        }
        match self {
            SliderId::Opacity => settings.appearance().opacity = n as u8,
            SliderId::Blur => settings.appearance().blur = n as u8,
            SliderId::CornerRadius => settings.appearance().corner_radius = n as u8,
            SliderId::Shadow => settings.appearance().shadow = n as u8,
            SliderId::BorderOpacity => settings.appearance().border_opacity = n as u8,
            SliderId::Tint => settings.appearance().tint = n as u8,
            SliderId::ColorTintStrength => settings.appearance().color_tint_strength = n as u8,
            SliderId::Sheen => settings.appearance().sheen = n as u8,
            SliderId::OpticalIntensity => settings.appearance().optical_intensity = n as u8,
            SliderId::ComposerFill => settings.appearance().composer_fill = n as u8,
            SliderId::InnerBorderOpacity => settings.appearance().inner_border_opacity = n as u8,
            SliderId::BorderWidth => settings.appearance().border_width = n as u8,
            SliderId::TopMargin => settings.appearance().top_margin = n as u8,
            SliderId::PanelWidth => settings.appearance().panel_width = n as u16,
            SliderId::MaxHeight => settings.appearance().max_height = n as u16,
            SliderId::FontScale => settings.appearance().font_scale = n as u8,
            SliderId::AnimationSpeed => settings.appearance().animation_speed = n as u8,
            SliderId::CaptureDelay => settings.draft.capture_delay_ms = n as u16,
            SliderId::JpegQuality => settings.draft.jpeg_quality = n as u8,
            SliderId::MaxImageWidth => settings.draft.max_image_width = n as u32,
            SliderId::PermissionTimeout => settings.draft.permission_timeout_mins = n as u8,
        }
        true
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Appearance,
    General,
    Accessibility,
    Providers,
    Capture,
    Prompts,
    Privacy,
    Notifications,
    Keys,
    Diagnostics,
}

use Page::*;

// Grouped with quiet spatial breaks instead of uppercase eyebrow labels.
const NAV_SECTIONS: [&[Page]; 3] = [
    &[Appearance, General, Accessibility],
    &[Providers, Capture, Prompts, Privacy],
    &[Notifications, Keys, Diagnostics],
];

impl Page {
    fn info(self) -> (&'static str, IconName, &'static str) {
        match self {
            Appearance => (
                "Appearance",
                IconName::Paintbrush,
                "appearance material glass smoke clear frost opal solid wallpaper blur opacity border radius shadow margin anchor top center bottom width panel speed animation ryoku color theme preset starter look quiet graphite airy clear daylight frost",
            ),
            General => (
                "General",
                IconName::Settings,
                "general profile balanced minimal private open expanded compact startup new chat confirm quit prewarm session agy auto scroll streaming tool activity escape cancel hide background task model reload config",
            ),
            Accessibility => (
                "Accessibility",
                IconName::Accessibility,
                "accessibility reduce motion animation speed high contrast opaque",
            ),
            Providers => (
                "Providers",
                IconName::Cpu,
                "providers provider backend agy opencode codex claude ollama local lm studio openai openrouter groq deepseek mistral gemini anthropic api key keyring secret-tool endpoint model url env fallback test connection",
            ),
            Capture => (
                "Screenshots",
                IconName::Camera,
                "screenshots capture region window monitor camera button default delay timer warn bypass size chip jpeg quality compression attachments width manual resolution",
            ),
            Prompts => (
                "Prompts",
                IconName::MessageSquare,
                "prompts quick prompts saved snippet template attach none full region reusable message",
            ),
            Privacy => (
                "Privacy",
                IconName::Shield,
                "privacy safe mode auto approve permission timeout session active grants revoke cancel task running idle ignore protected windows exclusions rule test matcher",
            ),
            Notifications => (
                "Notifications",
                IconName::Bell,
                "notifications background tasks finish permission alerts notify",
            ),
            Keys => (
                "Shortcuts",
                IconName::Keyboard,
                "shortcuts keyboard keys paste copy chat model region search save undo",
            ),
            Diagnostics => (
                "Diagnostics",
                IconName::Activity,
                "diagnostics health dependencies agy hyprctl grim slurp wl-copy wl-paste notify-send xdg-open hyprland blur layer rule user.lua copy config folder toml clear logs droppy.log saved model.json restore defaults reset tail",
            ),
        }
    }
}

fn contains_ascii_ci(haystack: &str, needle: &str) -> bool {
    let n = needle.as_bytes();
    n.is_empty()
        || haystack
            .as_bytes()
            .windows(n.len())
            .any(|w| w.eq_ignore_ascii_case(n))
}

struct DraftInputs {
    preset_name: Entity<InputState>,
    prompt_name: Entity<InputState>,
    prompt_body: Entity<InputState>,
    prompt_attach: PromptAttach,
    rule: Entity<InputState>,
    rule_test: Entity<InputState>,
    sliders: [Entity<SliderState>; SLIDER_COUNT],
}

struct PreviewState {
    pip: Arc<RenderImage>,
    expanded: bool,
    wallpaper: usize,
    cards: Vec<Arc<RenderImage>>,
    preview: Option<Arc<RenderImage>>,
    preview_error: Option<String>,
    pending: Option<Task<()>>,
    owner: Arc<()>,
}

struct OverlayState {
    status: Option<OverlayStatus>,
    checking: bool,
    refresh_pending: bool,
}

struct Settings {
    page: Page,
    appearance_tab: appearance::AppearanceTab,
    draft: Config,
    saved: Config,
    history: Vec<Config>,
    redo_history: Vec<Config>,
    last_slider_undo: Option<SliderId>,
    syncing: bool,
    load_error: Option<&'static str>,
    message: String,
    search: Entity<InputState>,
    inputs: DraftInputs,
    preview: PreviewState,
    swatches: Vec<Arc<RenderImage>>,
    overlay: OverlayState,
    providers: providers::ProvidersState,
    diag: diagnostics::DiagnosticsState,
    reset_confirm: bool,
    clear_logs_confirm: bool,
    clear_model_confirm: bool,
    clear_key_confirm: bool,
    editing_preset: Option<usize>,
    editing_prompt: Option<usize>,
    saving: bool,
    root_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Settings {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (loaded, load_error) = Config::load_with_reason();
        let mut this = Self::from_config(loaded.unwrap_or_default(), load_error, window, cx);
        this.start_background_work(cx);
        this
    }

    fn from_config(
        saved: Config,
        load_error: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search settings…"));
        let preset_name = cx.new(|cx| InputState::new(window, cx).placeholder("Preset name"));
        let prompt_name =
            cx.new(|cx| InputState::new(window, cx).placeholder("Short label (max 40 chars)"));
        let prompt_body =
            cx.new(|cx| InputState::new(window, cx).placeholder("Prompt text (max 512 chars)"));
        let rule =
            cx.new(|cx| InputState::new(window, cx).placeholder("Window title or app class"));
        let rule_test =
            cx.new(|cx| InputState::new(window, cx).placeholder("e.g. KeePassXC — vault.kdbx"));
        let mut subscriptions = vec![
            cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe_in(
                &preset_name,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if matches!(
                        event,
                        InputEvent::PressEnter {
                            secondary: false,
                            shift: false
                        }
                    ) {
                        this.save_preset(window, cx);
                    } else {
                        cx.notify();
                    }
                },
            ),
            cx.subscribe_in(
                &prompt_name,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if matches!(
                        event,
                        InputEvent::PressEnter {
                            secondary: false,
                            shift: false
                        }
                    ) {
                        this.add_quick_prompt(window, cx);
                    } else {
                        cx.notify();
                    }
                },
            ),
            cx.subscribe(&prompt_body, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe_in(&rule, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(
                    event,
                    InputEvent::PressEnter {
                        secondary: false,
                        shift: false
                    }
                ) {
                    this.add_ignore_rule(window, cx);
                } else {
                    cx.notify();
                }
            }),
            cx.subscribe(&rule_test, |_, _, _: &InputEvent, cx| cx.notify()),
        ];
        let sliders = ALL_SLIDERS.map(|id| {
            let (min, max, step) = id.spec();
            let value = id.read_from(&saved);
            cx.new(|_| {
                SliderState::new()
                    .min(min)
                    .max(max)
                    .step(step)
                    .default_value(value)
            })
        });
        for id in ALL_SLIDERS {
            let slider = &sliders[id as usize];
            let sub = cx.subscribe(slider, move |this, _, event: &SliderEvent, cx| {
                if let SliderEvent::Change(value) = event {
                    if this.syncing {
                        return;
                    }
                    let n = value.start().round();
                    if (id.read_from(&this.draft) - n).abs() < 0.5 {
                        return;
                    }
                    if this.last_slider_undo != Some(id) {
                        this.push_undo();
                        this.last_slider_undo = Some(id);
                    }
                    if !id.write_to(this, n) {
                        return;
                    }
                    if id.affects_preview() {
                        this.refresh(cx);
                    }
                    cx.notify();
                }
            });
            subscriptions.push(sub);
        }
        let pip = texture(
            image::load_from_memory(include_bytes!("../../assets/droppy-44.png"))
                .expect("embedded Pip image")
                .into_rgba8(),
        );
        let root_focus = cx.focus_handle();
        root_focus.focus(window, cx);
        subscriptions.push(cx.on_release(|s, cx| {
            for image in s.preview.cards.drain(..).chain(s.preview.preview.take()) {
                cx.drop_image(image, None);
            }
        }));
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |s, cx| s.can_close(window, cx))
                .unwrap_or(true)
        });
        let providers =
            providers::ProvidersState::new(&saved.provider, window, cx, &mut subscriptions);
        Self {
            page: Page::Appearance,
            appearance_tab: appearance::AppearanceTab::Glass,
            draft: saved.clone(),
            saved,
            history: Vec::new(),
            redo_history: Vec::new(),
            last_slider_undo: None,
            syncing: false,
            load_error,
            message: String::new(),
            search,
            inputs: DraftInputs {
                preset_name,
                prompt_name,
                prompt_body,
                prompt_attach: PromptAttach::None,
                rule,
                rule_test,
                sliders,
            },
            preview: PreviewState {
                pip,
                expanded: true,
                wallpaper: 0,
                cards: Vec::new(),
                preview: None,
                preview_error: None,
                pending: None,
                owner: Arc::new(()),
            },
            swatches: (0..3).map(wallpaper::wallpaper_swatch).collect(),
            overlay: OverlayState {
                status: None,
                checking: false,
                refresh_pending: false,
            },
            providers,
            diag: diagnostics::DiagnosticsState::default(),
            reset_confirm: false,
            clear_logs_confirm: false,
            clear_model_confirm: false,
            clear_key_confirm: false,
            editing_preset: None,
            editing_prompt: None,
            saving: false,
            root_focus,
            _subscriptions: subscriptions,
        }
    }

    fn refresh_cards(&mut self, cx: &mut Context<Self>) {
        let wallpaper = self.preview.wallpaper;
        cx.spawn(async move |this, cx| {
            let cards = cx
                .background_executor()
                .spawn(async move {
                    appearance::MATERIALS
                        .map(|(material, _)| wallpaper::material_card(wallpaper, material))
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                // Discard stale card batches if the user changed wallpaper again.
                if s.preview.wallpaper != wallpaper {
                    return;
                }
                s.preview.cards = cards.into();
                cx.notify();
            });
        })
        .detach();
    }

    fn start_background_work(&mut self, cx: &mut Context<Self>) {
        self.refresh_cards(cx);
        self.refresh(cx);
        self.check_overlay(cx);
    }

    pub(crate) fn appearance_ref(&self) -> Appearance {
        self.draft.appearance.clone().unwrap_or_default()
    }

    pub(crate) fn appearance(&mut self) -> &mut Appearance {
        self.draft
            .appearance
            .get_or_insert_with(Appearance::default)
    }

    pub(crate) fn clear_history(&mut self) {
        self.history.clear();
        self.redo_history.clear();
        self.last_slider_undo = None;
        self.providers.last_field_undo = None;
    }

    pub(crate) fn push_undo(&mut self) {
        self.last_slider_undo = None;
        self.providers.last_field_undo = None;
        if self.history.last() == Some(&self.draft) {
            return;
        }
        if self.history.len() >= MAX_UNDO {
            self.history.remove(0);
        }
        self.redo_history.clear();
        self.history.push(self.draft.clone());
    }

    pub(crate) fn replace_draft(
        &mut self,
        next: Config,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prev_provider = self.draft.provider.clone();
        self.draft = next;
        self.providers.clear_drafts();
        if self.draft.provider != prev_provider {
            self.providers.test_result = None;
        }
        if self.draft.provider.active != prev_provider.active
            || self.draft.provider.effective_endpoint() != prev_provider.effective_endpoint()
        {
            self.providers.ollama_models.clear();
            self.providers.models_error = None;
        }
        self.sync_controls(window, cx);
    }

    pub(crate) fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prev) = self.history.pop() else {
            return;
        };
        if self.redo_history.len() >= MAX_UNDO {
            self.redo_history.remove(0);
        }
        self.redo_history.push(self.draft.clone());
        self.last_slider_undo = None;
        self.providers.last_field_undo = None;
        self.message.clear();
        self.replace_draft(prev, window, cx);
        cx.notify();
    }

    pub(crate) fn redo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(next) = self.redo_history.pop() else {
            return;
        };
        if self.history.len() >= MAX_UNDO {
            self.history.remove(0);
        }
        self.history.push(self.draft.clone());
        self.last_slider_undo = None;
        self.providers.last_field_undo = None;
        self.message.clear();
        self.replace_draft(next, window, cx);
        cx.notify();
    }

    pub(crate) fn reset_slider(
        &mut self,
        id: SliderId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let default = id.default_value();
        if (id.read_from(&self.draft) - default).abs() < 0.5 {
            return;
        }
        self.push_undo();
        id.write_to(self, default);
        self.inputs.sliders[id as usize].update(cx, |s, cx| s.set_value(default, window, cx));
        if id.affects_preview() {
            self.refresh(cx);
        }
        cx.notify();
    }

    fn sync_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.syncing = true;
        for id in ALL_SLIDERS {
            let value = id.read_from(&self.draft);
            self.inputs.sliders[id as usize].update(cx, |s, cx| s.set_value(value, window, cx));
        }
        self.sync_provider_inputs(window, cx);
        self.syncing = false;
        self.refresh(cx);
    }

    pub(crate) fn check_overlay(&mut self, cx: &mut Context<Self>) {
        if self.overlay.checking {
            self.overlay.refresh_pending = true;
            return;
        }
        self.overlay.checking = true;
        self.overlay.refresh_pending = false;
        cx.spawn(async move |this, cx| {
            let status = cx
                .background_executor()
                .spawn(async move { preview::overlay_status() })
                .await;
            let _ = this.update(cx, |s, cx| {
                let pending = s.overlay.refresh_pending;
                s.overlay.checking = false;
                s.overlay.refresh_pending = false;
                s.overlay.status = Some(status);
                if pending {
                    s.check_overlay(cx);
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let request = Request {
            appearance: self.draft.appearance.clone(),
            expanded: self.preview.expanded,
            wallpaper: self.preview.wallpaper,
        };
        // Replacing the task cancels queued slider updates. Never spawn per pixel.
        self.preview.owner = Arc::new(());
        let owner = Arc::downgrade(&self.preview.owner);
        self.preview.pending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(85))
                .await;
            let output = cx
                .background_executor()
                .spawn(async move { request.render(owner) })
                .await;
            let _ = this.update(cx, |s, cx| {
                if let Some(old) = s.preview.preview.take() {
                    cx.drop_image(old, None);
                }
                match output {
                    Ok(image) => {
                        s.preview.preview = Some(image);
                        s.preview.preview_error = None;
                    }
                    Err(e) => s.preview.preview_error = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        if self.saving
            || self.load_error.is_some()
            || self.draft == self.saved
            || self.draft.provider.valid().is_err()
        {
            return;
        }
        let next = self.draft.clone();
        let previous = self.saved.clone();
        self.saving = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    next.save(&previous)?;
                    let reloaded = preview::reload_overlay();
                    Ok::<_, anyhow::Error>((next, reloaded))
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.saving = false;
                s.message = match result {
                    Ok((next, Ok(IpcOutcome::Applied))) => {
                        s.saved = next;
                        s.clear_history();
                        "Saved and applied".into()
                    }
                    Ok((next, Ok(IpcOutcome::NotRunning))) => {
                        s.saved = next;
                        s.clear_history();
                        "Saved (overlay not running)".into()
                    }
                    Ok((next, Err(e))) => {
                        s.saved = next;
                        s.clear_history();
                        format!("Saved — restart droppy to apply ({e})")
                    }
                    Err(e) => format!("Couldn’t save · {e}"),
                };
                s.check_overlay(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn can_close(&self, window: &mut Window, cx: &mut App) -> bool {
        if self.saving || window.has_active_dialog(cx) {
            return false;
        }
        if self.saved == self.draft {
            return true;
        }
        window.open_alert_dialog(cx, |dialog, _, _| {
            dialog
                .confirm()
                .title("Discard unsaved changes?")
                .description("Close settings without applying your changes.")
                .cancel_text("Keep editing")
                .ok_text("Discard changes")
                .on_ok(|_, window, _| {
                    window.remove_window();
                    true
                })
        });
        false
    }

    fn select_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::Providers && page != Page::Providers {
            self.providers
                .api_key
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.page = page;
        self.reset_confirm = false;
        self.clear_logs_confirm = false;
        self.clear_model_confirm = false;
        self.clear_key_confirm = false;
        self.editing_preset = None;
        self.editing_prompt = None;
        if page == Page::Diagnostics && !self.diag.loaded {
            self.refresh_diagnostics(cx);
        }
        if page == Page::Providers {
            self.refresh_binaries(cx);
        }
        if page == Page::Providers
            && self.draft.provider.active.supports_key()
            && self.providers.key_state.is_none()
            && !self.providers.checking_key
        {
            self.check_key_status(cx);
        }
        if page == Page::Privacy {
            self.check_overlay(cx);
        }
        cx.notify();
    }

    fn render_sidebar(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let ring = theme.ring;
        let query = self.search.read(cx).value();
        let trimmed = query.trim();

        let mut nav = v_flex().id("sidebar-nav").flex_1().min_h_0().gap_0p5();
        let visible = |p: &Page| trimmed.is_empty() || contains_ascii_ci(p.info().2, trimmed);
        let count = NAV_SECTIONS
            .iter()
            .flat_map(|pages| pages.iter().copied())
            .filter(visible)
            .count();
        let mut position = 0;
        let mut any = false;
        let mut first_section = true;

        for pages in NAV_SECTIONS {
            let matching: Vec<Page> = pages.iter().copied().filter(visible).collect();
            if matching.is_empty() {
                continue;
            }
            if !first_section {
                nav = nav.child(
                    div()
                        .mx_2()
                        .my_2()
                        .h(px(theme::HAIRLINE_PX))
                        .bg(theme.sidebar_border),
                );
            }
            first_section = false;
            any = true;

            for page in matching {
                let idx = position;
                position += 1;
                let (name, icon, _) = page.info();
                let active = self.page == page;
                let auto_on = page == Page::Privacy && self.draft.auto_approve_default;
                let mut item = h_flex()
                    .id(("nav", page as usize))
                    .tab_index(0)
                    .role(Role::Button)
                    .aria_label(name)
                    .aria_selected(active)
                    .gap_2p5()
                    .h_8()
                    .px_2p5()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(transparent_black())
                    .text_sm()
                    .when(active, |d| {
                        d.bg(theme.sidebar_accent)
                            .text_color(theme.sidebar_accent_foreground)
                            .font_weight(FontWeight::MEDIUM)
                    })
                    .when(!active, |d| {
                        d.text_color(theme.sidebar_foreground)
                            .hover(|d| d.bg(theme.muted).text_color(theme.foreground))
                    })
                    .active(|s| s.bg(theme.secondary_active))
                    .focus_visible(move |s| focus_ring(s, ring))
                    .child(Icon::new(icon).small())
                    .child(div().flex_1().child(name))
                    .on_key_down(cx.listener(move |s, event: &KeyDownEvent, window, cx| {
                        if group_key(event, idx, count, window, cx) {
                            cx.stop_propagation();
                            s.select_page(page, window, cx);
                        }
                    }))
                    .on_click(cx.listener(move |s, _, window, cx| {
                        s.select_page(page, window, cx);
                    }));
                if auto_on {
                    item = item.child(Tag::warning().outline().small().child("Auto"));
                } else if active {
                    item = item.child(div().size_1p5().rounded_full().bg(theme.primary));
                }
                nav = nav.child(item);
            }
        }
        if !any {
            nav = nav.child(
                div()
                    .px_2p5()
                    .py_4()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("No matches"),
            );
        }

        let overlay_state = self.overlay.status.as_ref().map(|s| s.state);
        let (status_color, status_label) = match overlay_state {
            Some(preview::OverlayState::Running) => (theme.success, "Running"),
            Some(preview::OverlayState::Stopped) => (theme.muted_foreground, "Stopped"),
            Some(preview::OverlayState::Unknown) => (theme.warning, "Status unavailable"),
            None => (theme.muted_foreground, "Checking…"),
        };

        let status_action = if overlay_state == Some(preview::OverlayState::Stopped) {
            Button::new("open-overlay")
                .ghost()
                .xsmall()
                .label("Open")
                .accessibility_label("Open overlay")
                .on_click(cx.listener(|s, _, _, cx| {
                    if let Err(error) = preview::open_overlay() {
                        s.message = format!("Couldn’t open overlay: {error}");
                        cx.notify();
                        return;
                    }
                    cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(450))
                            .await;
                        let _ = this.update(cx, |s, cx| s.check_overlay(cx));
                    })
                    .detach();
                    s.overlay.status = None;
                    cx.notify();
                }))
        } else {
            Button::new("refresh-overlay-status")
                .ghost()
                .xsmall()
                .icon(Icon::new(IconName::RefreshCw).small())
                .accessibility_label("Refresh droppy status")
                .tooltip("Refresh status")
                .on_click(cx.listener(|s, _, _, cx| {
                    s.check_overlay(cx);
                    cx.notify();
                }))
        };

        v_flex()
            .w(rems(theme::SIDEBAR_REM))
            .flex_none()
            .h_full()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .px_3()
                    .pt_4()
                    .pb_2()
                    .gap_3()
                    .child(
                        h_flex()
                            .gap_2p5()
                            .px_1p5()
                            .pb_1()
                            .child(img(self.preview.pip.clone()).size_7())
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.foreground)
                                    .child("droppy"),
                            ),
                    )
                    .child(
                        Input::new(&self.search)
                            .prefix(Icon::new(IconName::Search).small())
                            .cleanable(true),
                    )
                    .child(nav.overflow_y_scrollbar()),
            )
            .child(
                div().flex_none().p_3().child(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .bg(theme.group_box)
                        .border_1()
                        .border_color(theme.border)
                        .child(
                            h_flex()
                                .gap_2()
                                .child(div().size_1p5().rounded_full().bg(status_color))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(status_label),
                                ),
                        )
                        .child(status_action)
                        .into_any_element(),
                ),
            )
    }
}

// These groups contain consecutive, enabled tab stops. Keep arrow navigation
// inside the group while leaving Tab and modified shortcuts to GPUI.
fn group_key(
    event: &KeyDownEvent,
    index: usize,
    len: usize,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    if event.keystroke.modifiers.modified() {
        return false;
    }
    let target = match event.keystroke.key.as_str() {
        "enter" | "space" => return !event.is_held,
        "left" | "up" => index.saturating_sub(1),
        "right" | "down" => (index + 1).min(len - 1),
        "home" => 0,
        "end" => len - 1,
        _ => return false,
    };
    cx.stop_propagation();
    for _ in target..index {
        window.focus_prev(cx);
    }
    for _ in index..target {
        window.focus_next(cx);
    }
    false
}

// Hand-edited configurations may repeat names. Only equal names share a counter.
fn row_id(action: &str, name: &str, occurrence: usize) -> ElementId {
    ElementId::Name(format!("{action}:{occurrence}:{name}").into())
}

pub(crate) fn h_flex() -> Div {
    div().flex().flex_row().items_center()
}

pub(crate) fn v_flex() -> Div {
    div().flex().flex_col()
}

pub(crate) fn hint(cx: &App, label: impl Into<SharedString>) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(label.into())
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (title, _, _) = self.page.info();
        let dirty = self.saved != self.draft;
        let can_undo = !self.history.is_empty();
        let can_redo = !self.redo_history.is_empty();
        let provider_error = self.draft.provider.valid().err();
        let is_error = self.load_error.is_some()
            || provider_error.is_some()
            || self.message.starts_with("Couldn’t");
        let needs_restart = self.message.starts_with("Saved — restart");

        let status = if let Some(reason) = self.load_error {
            reason.to_string()
        } else if let Some(err) = provider_error {
            err.to_string()
        } else if self.saving {
            "Saving…".into()
        } else if dirty && self.message.is_empty() {
            "Unsaved changes".into()
        } else if dirty {
            format!("Unsaved changes · {}", self.message)
        } else {
            self.message.clone()
        };

        let mut body = v_flex().w_full().gap_5();
        if let Some(err) = self.load_error {
            body = body.child(
                Alert::error("config-load-error", err)
                    .title("Couldn’t load config.toml")
                    .visible(true),
            );
        }
        if self.load_error.is_some() {
            body = body.child(self.reload_button(cx));
        }
        if self.load_error.is_none() || self.page == Page::Diagnostics {
            body = body.child(self.page_content(window.viewport_size().width, cx));
        }

        let header_subtitle = match self.page {
            Page::Appearance => {
                let a = self.appearance_ref();
                let mat = match a.material {
                    Material::Smoke => "Smoke",
                    Material::Liquid => "Liquid Glass",
                    Material::Solid => "Solid",
                    Material::Clear => "Clear",
                    Material::Frost => "Frost",
                    Material::Opal => "Opal",
                };
                format!("{mat} · {}%", a.effective_opacity())
            }
            Page::General => "Window behavior, focus and config files".into(),
            Page::Accessibility => "Contrast, motion and readability".into(),
            Page::Providers => format!(
                "{} available · {} active",
                crate::config::ProviderKind::ALL.len(),
                self.draft.provider.active.label()
            ),
            Page::Capture => "Screen capture mode, delay and encoding".into(),
            Page::Prompts => {
                let count = self.draft.quick_prompts.len();
                format!(
                    "{count} saved {}",
                    if count == 1 { "prompt" } else { "prompts" }
                )
            }
            Page::Privacy => "Approvals, sandbox defaults and protected windows".into(),
            Page::Notifications => "Task completion and permission alerts".into(),
            Page::Keys => "Overlay and settings keybindings".into(),
            Page::Diagnostics => "Dependencies, compositor blur and logs".into(),
        };
        let header = h_flex()
            .h(rems(theme::CHROME_REM))
            .flex_none()
            .gap_2()
            .px_6()
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.foreground)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(header_subtitle),
                    ),
            )
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .pr_1()
                    .child(div().size_1p5().rounded_full().bg(if dirty {
                        theme.warning
                    } else {
                        theme.success
                    }))
                    .child(
                        div()
                            .text_xs()
                            .text_color(if dirty {
                                theme.warning
                            } else {
                                theme.muted_foreground
                            })
                            .child(if self.saving {
                                "Saving…"
                            } else if dirty {
                                "Unsaved"
                            } else {
                                "Saved"
                            }),
                    ),
            )
            .when(dirty, |d| {
                d.child(
                    Button::new("header-revert")
                        .ghost()
                        .small()
                        .label("Revert")
                        .disabled(self.saving)
                        .on_click(cx.listener(|s, _, window, cx| {
                            s.push_undo();
                            let saved = s.saved.clone();
                            s.message.clear();
                            s.replace_draft(saved, window, cx);
                        })),
                )
            })
            .child(
                Button::new("header-apply")
                    .primary()
                    .small()
                    .label("Apply")
                    .disabled(
                        !dirty
                            || self.saving
                            || self.load_error.is_some()
                            || provider_error.is_some(),
                    )
                    .on_click(cx.listener(|s, _, _, cx| s.apply(cx))),
            )
            .child(
                Button::new("close-settings")
                    .ghost()
                    .small()
                    .icon(Icon::new(IconName::X))
                    .accessibility_label("Close settings")
                    .tooltip("Close")
                    .on_click(cx.listener(|s, _, window, cx| {
                        if s.can_close(window, cx) {
                            window.remove_window();
                        }
                    })),
            );

        let show_footer = self.saving
            || can_undo
            || can_redo
            || is_error
            || !self.message.is_empty()
            || provider_error.is_some();
        let footer = h_flex()
            .flex_none()
            .h(rems(theme::CHROME_REM))
            .gap_2()
            .px_6()
            .border_t_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(if is_error {
                        theme.danger
                    } else if dirty || needs_restart {
                        theme.warning
                    } else {
                        theme.muted_foreground
                    })
                    .child(status),
            )
            .when(
                provider_error.is_some() && self.page != Page::Providers,
                |d| {
                    d.child(
                        Button::new("fix-in-providers")
                            .ghost()
                            .small()
                            .label("Fix in Providers")
                            .on_click(cx.listener(|s, _, window, cx| {
                                s.select_page(Page::Providers, window, cx);
                            })),
                    )
                },
            )
            .when(can_undo, |d| {
                d.child(
                    Button::new("undo-settings")
                        .ghost()
                        .small()
                        .label("Undo")
                        .tooltip("Undo (Ctrl+Z)")
                        .disabled(self.saving)
                        .on_click(cx.listener(|s, _, window, cx| s.undo(window, cx))),
                )
            })
            .when(can_redo, |d| {
                d.child(
                    Button::new("redo-settings")
                        .ghost()
                        .small()
                        .label("Redo")
                        .tooltip("Redo (Ctrl+Shift+Z)")
                        .disabled(self.saving)
                        .on_click(cx.listener(|s, _, window, cx| s.redo(window, cx))),
                )
            })
            .when(dirty, |d| {
                d.child(
                    Button::new("discard-settings")
                        .ghost()
                        .small()
                        .label("Discard")
                        .disabled(self.saving)
                        .on_click(cx.listener(|s, _, window, cx| {
                            s.push_undo();
                            let saved = s.saved.clone();
                            s.message.clear();
                            s.replace_draft(saved, window, cx);
                        })),
                )
            });

        let content = v_flex()
            .id(("page", self.page as usize))
            .flex_1()
            .min_h_0()
            .px_6()
            .pt_1()
            .pb_8()
            .child(body)
            .overflow_y_scrollbar();

        h_flex()
            .key_context("DroppySettings")
            .track_focus(&self.root_focus)
            .on_action(cx.listener(|s, _: &FocusSearch, window, cx| {
                s.search.read(cx).focus_handle(cx).focus(window, cx);
            }))
            .on_action(cx.listener(|s, _: &ApplySettings, _, cx| {
                s.apply(cx);
            }))
            .on_action(cx.listener(|s, _: &UndoChange, window, cx| {
                s.undo(window, cx);
            }))
            .on_action(cx.listener(|s, _: &RedoChange, window, cx| {
                s.redo(window, cx);
            }))
            .on_action(cx.listener(|s, _: &ClearSearch, window, cx| {
                if s.reset_confirm
                    || s.clear_logs_confirm
                    || s.clear_model_confirm
                    || s.clear_key_confirm
                    || s.editing_preset.is_some()
                    || s.editing_prompt.is_some()
                {
                    s.reset_confirm = false;
                    s.clear_logs_confirm = false;
                    s.clear_model_confirm = false;
                    s.clear_key_confirm = false;
                    s.editing_preset = None;
                    s.editing_prompt = None;
                    cx.notify();
                } else if s.search.read(cx).focus_handle(cx).is_focused(window)
                    && !s.search.read(cx).value().is_empty()
                {
                    s.search
                        .update(cx, |input, cx| input.set_value("", window, cx));

                    cx.notify();
                }
            }))
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(self.render_sidebar(cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(header)
                    .child(content)
                    .when(show_footer, |d| d.child(footer)),
            )
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(assets::AllAssets)
        .run(|cx| {
            gpui_kit::init(cx);

            cx.bind_keys([
                KeyBinding::new("ctrl-k", FocusSearch, Some("DroppySettings")),
                KeyBinding::new("ctrl-s", ApplySettings, Some("DroppySettings")),
                KeyBinding::new("ctrl-z", UndoChange, Some("DroppySettings")),
                KeyBinding::new("ctrl-shift-z", RedoChange, Some("DroppySettings")),
                KeyBinding::new("ctrl-y", RedoChange, Some("DroppySettings")),
                KeyBinding::new("escape", ClearSearch, Some("DroppySettings")),
            ]);
            let (width, height) = theme::DEFAULT_WINDOW;
            let (min_width, min_height) = theme::MIN_WINDOW;
            let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(min_width), px(min_height))),
                app_id: Some("droppy-settings".into()),
                titlebar: Some(TitlebarOptions {
                    title: Some("droppy settings".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            gpui_kit::open_window(options, cx, |window, cx| {
                theme::follow_desktop(window, cx);
                cx.new(|cx| Settings::new(window, cx))
            })
            .detach_and_log_err(cx);
        });
}

#[cfg(test)]
mod tests {
    use super::{NAV_SECTIONS, contains_ascii_ci};

    #[test]
    fn slider_indices_match_their_controls() {
        for (index, id) in super::ALL_SLIDERS.into_iter().enumerate() {
            assert_eq!(id as usize, index);
        }
    }

    #[test]
    fn top_margin_read_allows_full_zero_to_eighty_range() {
        let mut cfg = super::Config::default();
        for val in [0u8, 8, 16, 40, 80] {
            cfg.appearance
                .get_or_insert_with(Default::default)
                .top_margin = val;
            assert_eq!(super::SliderId::TopMargin.read_from(&cfg), val as f32);
        }
    }

    #[test]
    fn sidebar_keywords_are_lowercase_ascii_with_title_prefix() {
        for pages in NAV_SECTIONS {
            for page in pages {
                let (name, _, words) = page.info();
                assert!(
                    words
                        .bytes()
                        .all(|b| b.is_ascii() && !b.is_ascii_uppercase()),
                    "keywords for {name} must be lowercase ASCII"
                );
                let title = name.to_ascii_lowercase();
                assert!(
                    words.starts_with(&title),
                    "keywords for {name} must start with {title:?}"
                );
            }
        }
        assert!(contains_ascii_ci("appearance material blur", "BLUR"));
        assert!(contains_ascii_ci(
            "appearance material blur",
            "Appearance Mat"
        ));
        assert!(contains_ascii_ci("anything", ""));
        assert!(!contains_ascii_ci("short", "longer than haystack"));
        assert!(!contains_ascii_ci("appearance", "é"));
    }
}

#[cfg(all(test, feature = "driver"))]
mod ui_tests {
    use super::{Config, Page, Settings};
    use gpui_kit::Focusable;
    use gpui_kit::{AppContext, Context, TestAppContext, component::WindowExt, px, size};
    use gpui_kit::{base::Root, test::TestWindowExt};

    #[gpui_kit::test]
    fn keyboard_navigation_and_dirty_close(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let mut settings = None;
        let handle = cx.open_window(
            size(px(760.), px(540.)),
            |window, cx: &mut Context<Root>| {
                let view = cx.new(|cx| Settings::from_config(Config::default(), None, window, cx));
                settings = Some(view.clone());
                Root::new(view, window, cx)
            },
        );
        let view = settings.unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(view.read(cx).root_focus.is_focused(window));
            assert!(view.update(cx, |s, cx| s.can_close(window, cx)));
            // Search, then the first navigation item.
            view.read(cx)
                .search
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
            window.press("tab", cx);
            window.press("down", cx);
            window.press("enter", cx);
            assert!(view.read(cx).page == Page::General);
            // Move through the remaining navigation and header controls.
            window.press("end", cx);
            for _ in 0..3 {
                window.press("tab", cx);
            }
            window.press("right", cx);
            window.press("space", cx);
            assert!(
                view.read(cx).message.contains("Minimal"),
                "{}",
                view.read(cx).message
            );
            assert!(!view.update(cx, |s, cx| s.can_close(window, cx)));
            assert!(window.has_active_dialog(cx));
            window.press("escape", cx);
            assert!(!window.has_active_dialog(cx));
            assert!(view.read(cx).draft.new_chat_on_open);
            for page in super::NAV_SECTIONS.into_iter().flatten() {
                view.update(cx, |s, cx| {
                    s.page = *page;
                    s.draft.ignore_windows = vec!["Duplicate".into(); 2];
                    cx.notify();
                });
                window.render_frame(cx);
            }
            view.update(cx, |s, cx| {
                s.page = Page::Appearance;
                s.draft = s.saved.clone();
                s.load_error = Some("Invalid configuration");
                cx.notify();
            });
            window.render_frame(cx);
            assert!(window.find("reload-config").visible());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn undo_redo_and_new_edit_clears_redo_stack(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let mut settings = None;
        let handle = cx.open_window(
            size(px(760.), px(540.)),
            |window, cx: &mut Context<Root>| {
                let view = cx.new(|cx| Settings::from_config(Config::default(), None, window, cx));
                settings = Some(view.clone());
                Root::new(view, window, cx)
            },
        );
        let view = settings.unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            view.update(cx, |s, cx| {
                s.push_undo();
                s.draft.new_chat_on_open = true;
                s.push_undo();
                let before_toggle = s.draft.confirm_quit_active;
                s.draft.confirm_quit_active = !before_toggle;
                assert_eq!(s.history.len(), 2);
                s.undo(window, cx);
                assert_eq!(s.draft.confirm_quit_active, before_toggle);
                assert_eq!(s.redo_history.len(), 1);
                s.redo(window, cx);
                assert_eq!(s.draft.confirm_quit_active, !before_toggle);
                s.undo(window, cx);
                s.push_undo();
                s.draft.prewarm_session = false;
                assert!(s.redo_history.is_empty());
                // DRP-072: clear_history drops both undo and redo stacks plus coalescing state.
                s.undo(window, cx);
                assert!(!s.redo_history.is_empty());
                s.last_slider_undo = Some(super::SliderId::Opacity);
                s.clear_history();
                assert!(s.history.is_empty());
                assert!(s.redo_history.is_empty());
                assert!(s.last_slider_undo.is_none());
            });
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn search_persists_provider_drafts_stash_and_escape_cancels_confirms(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.bind_keys([gpui_kit::KeyBinding::new(
                "escape",
                super::ClearSearch,
                Some("DroppySettings"),
            )]);
        });
        let mut settings = None;
        let handle = cx.open_window(
            size(px(760.), px(540.)),
            |window, cx: &mut Context<Root>| {
                let view = cx.new(|cx| Settings::from_config(Config::default(), None, window, cx));
                settings = Some(view.clone());
                Root::new(view, window, cx)
            },
        );
        let view = settings.unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            view.update(cx, |s, cx| {
                s.search
                    .update(cx, |input, cx| input.set_value("privacy", window, cx));
                s.select_page(Page::Privacy, window, cx);
                assert_eq!(s.search.read(cx).value().as_ref(), "privacy");

                s.reset_confirm = true;
                s.clear_logs_confirm = true;
                s.clear_model_confirm = true;
                s.clear_key_confirm = true;
                s.editing_preset = Some(0);
                s.editing_prompt = Some(0);
                cx.notify();
            });
            window.render_frame(cx);
            window.press("escape", cx);
            let s = view.read(cx);
            assert!(!s.reset_confirm);
            assert!(!s.clear_logs_confirm);
            assert!(!s.clear_model_confirm);
            assert!(!s.clear_key_confirm);
            assert!(s.editing_preset.is_none());
            assert!(s.editing_prompt.is_none());

            view.update(cx, |s, cx| {
                s.draft.provider.active = crate::config::ProviderKind::OpenAiCompat;
                s.draft.provider.model = Some("gpt-4o-mini".into());
                s.select_provider(crate::config::ProviderKind::Ollama, window, cx);
                assert_eq!(s.draft.provider.model, None);
                s.select_provider(crate::config::ProviderKind::OpenAiCompat, window, cx);
                assert_eq!(s.draft.provider.model.as_deref(), Some("gpt-4o-mini"));

                // Switching away stashes OpenAiCompat; replace_draft clears stashed drafts.
                s.select_provider(crate::config::ProviderKind::Ollama, window, cx);
                s.replace_draft(s.saved.clone(), window, cx);
                s.select_provider(crate::config::ProviderKind::OpenAiCompat, window, cx);
                assert_eq!(s.draft.provider.model, None);
            });
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn color_tint_pick_syncs_slider_and_skips_noop_undo(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let mut settings = None;
        let handle = cx.open_window(
            size(px(760.), px(540.)),
            |window, cx: &mut Context<Root>| {
                let view = cx.new(|cx| Settings::from_config(Config::default(), None, window, cx));
                settings = Some(view.clone());
                Root::new(view, window, cx)
            },
        );
        let view = settings.unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            view.update(cx, |s, cx| {
                s.appearance().color_tint = None;
                s.appearance().color_tint_strength = 0;
                s.clear_history();

                // Re-selecting None is a no-op and pushes no undo snapshot.
                s.pick_color_tint(None, window, cx);
                assert!(s.history.is_empty());

                // Picking a tint with strength 0 auto-sets strength to 35 and syncs the slider.
                s.pick_color_tint(Some("#7c6af0".into()), window, cx);
                assert_eq!(s.history.len(), 1);
                assert_eq!(s.appearance_ref().color_tint.as_deref(), Some("#7c6af0"));
                assert_eq!(s.appearance_ref().color_tint_strength, 35);
                let slider_val = s.inputs.sliders[super::SliderId::ColorTintStrength as usize]
                    .read(cx)
                    .value()
                    .start();
                assert_eq!(slider_val, 35.);

                // Re-selecting the same tint is a no-op.
                s.pick_color_tint(Some("#7c6af0".into()), window, cx);
                assert_eq!(s.history.len(), 1);
            });
        })
        .unwrap();
    }
}
