//! Standalone settings process. Keep the GPUI dependency graph out of droppy.
mod appearance;
#[path = "../../src/config.rs"]
mod config;
mod diagnostics;
mod pages;
mod persistence;
mod preview;
mod prompts;
mod providers;
mod theme;
mod wallpaper;

mod log {
    pub fn line(message: &str) {
        eprintln!("{message}");
    }
}

use config::{
    Anchor, Appearance, AppearancePreset, CameraMode, Config, EscapeMode, Material, PromptAttach,
    QuickPrompt, ScreenMode,
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme, Disableable, Icon, Sizable,
        alert::Alert,
        button::*,
        input::{Input, InputEvent, InputState},
        kbd::Kbd,
        slider::{Slider, SliderEvent, SliderState},
        switch::Switch,
        tag::Tag,
        tooltip::Tooltip,
    },
    prelude::*,
    *,
};
use preview::{IpcOutcome, OverlayState, OverlayStatus, Request, texture};
use std::{sync::Arc, time::Duration};

const MAX_UNDO: usize = 20;

actions!(
    droppy_settings,
    [FocusSearch, ApplySettings, UndoChange, ClearSearch]
);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SliderId {
    Opacity = 0,
    Blur = 1,
    CornerRadius = 2,
    Shadow = 3,
    BorderOpacity = 4,
    TopMargin = 5,
    PanelWidth = 6,
    AnimationSpeed = 7,
    CaptureDelay = 8,
    JpegQuality = 9,
    MaxImageWidth = 10,
    PermissionTimeout = 11,
}

const SLIDER_COUNT: usize = 12;
const ALL_SLIDERS: [SliderId; SLIDER_COUNT] = [
    SliderId::Opacity,
    SliderId::Blur,
    SliderId::CornerRadius,
    SliderId::Shadow,
    SliderId::BorderOpacity,
    SliderId::TopMargin,
    SliderId::PanelWidth,
    SliderId::AnimationSpeed,
    SliderId::CaptureDelay,
    SliderId::JpegQuality,
    SliderId::MaxImageWidth,
    SliderId::PermissionTimeout,
];

impl SliderId {
    fn spec(self) -> (f32, f32, f32) {
        match self {
            SliderId::Opacity => (0., 100., 1.),
            SliderId::Blur => (0., 64., 1.),
            SliderId::CornerRadius => (16., 32., 1.),
            SliderId::Shadow => (0., 100., 1.),
            SliderId::BorderOpacity => (0., 100., 1.),
            SliderId::TopMargin => (16., 80., 2.),
            SliderId::PanelWidth => (420., 580., 10.),
            SliderId::AnimationSpeed => (0., 200., 5.),
            SliderId::CaptureDelay => (0., 5000., 250.),
            SliderId::JpegQuality => (60., 95., 1.),
            SliderId::MaxImageWidth => (640., 3840., 10.),
            SliderId::PermissionTimeout => (2., 30., 1.),
        }
    }

    pub(crate) fn unit(self) -> &'static str {
        match self {
            SliderId::Opacity
            | SliderId::Shadow
            | SliderId::BorderOpacity
            | SliderId::AnimationSpeed
            | SliderId::JpegQuality => "%",
            SliderId::Blur
            | SliderId::CornerRadius
            | SliderId::TopMargin
            | SliderId::PanelWidth
            | SliderId::MaxImageWidth => "px",
            SliderId::CaptureDelay => "ms",
            SliderId::PermissionTimeout => "min",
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
            SliderId::TopMargin => a.top_margin as f32,
            SliderId::PanelWidth => a.panel_width as f32,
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
                | SliderId::PanelWidth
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
            SliderId::TopMargin => (a.top_margin as f32).clamp(16., 80.),
            SliderId::PanelWidth => a.panel_width as f32,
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
            SliderId::TopMargin => settings.appearance().top_margin = n as u8,
            SliderId::PanelWidth => settings.appearance().panel_width = n as u16,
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
                "material glass smoke clear frost opal solid wallpaper blur opacity border radius shadow margin anchor top center bottom width panel speed animation accent ryoku color theme preset starter look quiet graphite airy clear daylight frost",
            ),
            General => (
                "General",
                IconName::Settings,
                "profile balanced minimal private open expanded compact startup new chat confirm quit prewarm session agy auto scroll streaming tool activity escape cancel hide background task model reload config",
            ),
            Accessibility => (
                "Accessibility",
                IconName::Accessibility,
                "reduce motion animation speed high contrast opaque",
            ),
            Providers => (
                "Providers",
                IconName::Cpu,
                "provider backend agy opencode codex claude ollama local lm studio openai openrouter groq deepseek mistral gemini anthropic api key keyring secret-tool endpoint model url env fallback test connection",
            ),
            Capture => (
                "Screenshots",
                IconName::Camera,
                "capture region window monitor camera button default delay timer warn bypass size chip jpeg quality compression attachments width manual resolution",
            ),
            Prompts => (
                "Prompts",
                IconName::MessageSquare,
                "quick prompts saved snippet template attach none full region reusable message",
            ),
            Privacy => (
                "Privacy",
                IconName::Shield,
                "safe mode auto approve permission timeout session active grants revoke cancel task running idle ignore protected windows exclusions rule test matcher",
            ),
            Notifications => (
                "Notifications",
                IconName::Bell,
                "background tasks finish permission alerts notify",
            ),
            Keys => (
                "Shortcuts",
                IconName::Keyboard,
                "keyboard keys paste copy chat model region search save undo",
            ),
            Diagnostics => (
                "Diagnostics",
                IconName::Activity,
                "health dependencies agy hyprctl grim slurp wl-copy wl-paste notify-send xdg-open hyprland blur layer rule user.lua copy config folder toml clear logs droppy.log saved model.json restore defaults reset tail",
            ),
        }
    }
}

struct Settings {
    page: Page,
    draft: Config,
    saved: Config,
    history: Vec<Config>,
    last_slider_undo: Option<SliderId>,
    syncing: bool,
    load_error: Option<&'static str>,
    message: String,
    search: Entity<InputState>,
    preset_name: Entity<InputState>,
    prompt_name: Entity<InputState>,
    prompt_body: Entity<InputState>,
    prompt_attach: PromptAttach,
    rule: Entity<InputState>,
    rule_test: Entity<InputState>,
    sliders: [Entity<SliderState>; SLIDER_COUNT],
    pip: Arc<RenderImage>,
    expanded: bool,
    wallpaper: usize,
    preview: Option<Arc<RenderImage>>,
    preview_error: Option<String>,
    overlay_status: Option<OverlayStatus>,
    checking_overlay: bool,
    providers: providers::ProvidersState,
    diag: diagnostics::DiagnosticsState,
    reset_confirm: bool,
    pending: Option<Task<()>>,
    saving: bool,
    root_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Settings {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (loaded, load_error) = Config::load_with_reason();
        let saved = loaded.unwrap_or_default();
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
            cx.subscribe(&preset_name, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&prompt_name, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&prompt_body, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&rule, |_, _, _: &InputEvent, cx| cx.notify()),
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
        let providers =
            providers::ProvidersState::new(&saved.provider, window, cx, &mut subscriptions);
        let mut this = Self {
            page: Page::Appearance,
            draft: saved.clone(),
            saved,
            history: Vec::new(),
            last_slider_undo: None,
            syncing: false,
            load_error,
            message: String::new(),
            search,
            preset_name,
            prompt_name,
            prompt_body,
            prompt_attach: PromptAttach::None,
            rule,
            rule_test,
            sliders,
            pip,
            expanded: true,
            wallpaper: 0,
            preview: None,
            preview_error: None,
            overlay_status: None,
            checking_overlay: false,
            providers,
            diag: diagnostics::DiagnosticsState::default(),
            reset_confirm: false,
            pending: None,
            saving: false,
            root_focus,
            _subscriptions: subscriptions,
        };
        this.refresh(cx);
        this.check_overlay(cx);
        this
    }

    pub(crate) fn appearance_ref(&self) -> Appearance {
        self.draft.appearance.clone().unwrap_or_default()
    }

    pub(crate) fn appearance(&mut self) -> &mut Appearance {
        self.draft
            .appearance
            .get_or_insert_with(Appearance::default)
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
        self.last_slider_undo = None;
        self.providers.last_field_undo = None;
        self.message.clear();
        self.replace_draft(prev, window, cx);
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
        self.sliders[id as usize].update(cx, |s, cx| s.set_value(default, window, cx));
        if id.affects_preview() {
            self.refresh(cx);
        }
        cx.notify();
    }

    fn sync_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.syncing = true;
        for id in ALL_SLIDERS {
            let value = id.read_from(&self.draft);
            self.sliders[id as usize].update(cx, |s, cx| s.set_value(value, window, cx));
        }
        self.sync_provider_inputs(window, cx);
        self.syncing = false;
        self.refresh(cx);
    }

    pub(crate) fn check_overlay(&mut self, cx: &mut Context<Self>) {
        if self.checking_overlay {
            return;
        }
        self.checking_overlay = true;
        cx.spawn(async move |this, cx| {
            let status = cx
                .background_executor()
                .spawn(async move { preview::overlay_status() })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.checking_overlay = false;
                s.overlay_status = Some(status);
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let request = Request {
            appearance: self.draft.appearance.clone(),
            expanded: self.expanded,
            wallpaper: self.wallpaper,
        };
        // Replacing the task cancels queued slider updates. Never spawn per pixel.
        self.pending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(85))
                .await;
            let output = cx
                .background_executor()
                .spawn(async move { request.render() })
                .await;
            let _ = this.update(cx, |s, cx| {
                if let Some(old) = s.preview.take() {
                    cx.drop_image(old, None);
                }
                match output {
                    Ok(image) => {
                        s.preview = Some(image);
                        s.preview_error = None;
                    }
                    Err(e) => s.preview_error = Some(e.to_string()),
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
                        s.history.clear();
                        s.last_slider_undo = None;
                        s.providers.last_field_undo = None;
                        "Saved and applied".into()
                    }
                    Ok((next, Ok(IpcOutcome::NotRunning))) => {
                        s.saved = next;
                        s.history.clear();
                        s.last_slider_undo = None;
                        s.providers.last_field_undo = None;
                        "Saved (overlay not running)".into()
                    }
                    Ok((next, Err(e))) => {
                        s.saved = next;
                        s.history.clear();
                        s.last_slider_undo = None;
                        s.providers.last_field_undo = None;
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

    fn select_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        self.reset_confirm = false;
        self.search
            .update(cx, |input, cx| input.set_value("", window, cx));
        if page == Page::Diagnostics && !self.diag.loaded {
            self.refresh_diagnostics(cx);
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
        let query = self.search.read(cx).value().to_lowercase();
        let trimmed = query.trim();

        let mut nav = v_flex()
            .id("sidebar-nav")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_0p5();
        let mut any = false;
        let mut first_section = true;

        for pages in NAV_SECTIONS {
            let matching: Vec<Page> = pages
                .iter()
                .copied()
                .filter(|p| {
                    let (name, _, words) = p.info();
                    trimmed.is_empty() || format!("{name} {words}").to_lowercase().contains(trimmed)
                })
                .collect();
            if matching.is_empty() {
                continue;
            }
            if !first_section {
                nav = nav.child(div().mx_2().my_2().h(px(1.)).bg(theme.sidebar_border));
            }
            first_section = false;
            any = true;

            for page in matching {
                let (name, icon, _) = page.info();
                let active = self.page == page;
                let auto_on = page == Page::Privacy && self.draft.auto_approve_default;
                let mut item = h_flex()
                    .id(("nav", page as usize))
                    .tab_index(0)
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
                    .focus_visible(move |s| s.border_color(ring))
                    .child(Icon::new(icon).small())
                    .child(div().flex_1().child(name))
                    .on_key_down(cx.listener(move |s, event: &KeyDownEvent, window, cx| {
                        if is_activate_key(event) {
                            cx.stop_propagation();
                            s.select_page(page, window, cx);
                        }
                    }))
                    .on_click(cx.listener(move |s, _, window, cx| {
                        s.select_page(page, window, cx);
                    }));
                if auto_on {
                    item = item.child(Tag::warning().outline().small().child("Auto"));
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

        let overlay_state = self.overlay_status.as_ref().map(|s| s.state);
        let (status_color, status_label) = match overlay_state {
            Some(OverlayState::Running) => (theme.success, "Running"),
            Some(OverlayState::Stopped) => (theme.muted_foreground, "Stopped"),
            Some(OverlayState::Unknown) => (theme.warning, "Status unavailable"),
            None => (theme.muted_foreground, "Checking…"),
        };

        let status_action = if overlay_state == Some(OverlayState::Stopped) {
            Button::new("open-overlay")
                .ghost()
                .xsmall()
                .label("Open")
                .on_click(cx.listener(|s, _, _, cx| {
                    let _ = preview::open_overlay();
                    cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(450))
                            .await;
                        let _ = this.update(cx, |s, cx| s.check_overlay(cx));
                    })
                    .detach();
                    s.overlay_status = None;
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
            .w(rems(13.5))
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
                            .child(img(self.pip.clone()).size_7())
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
                    .child(nav),
            )
            .child(
                h_flex()
                    .flex_none()
                    .justify_between()
                    .px_4()
                    .py_2p5()
                    .border_t_1()
                    .border_color(theme.sidebar_border)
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
                    .child(status_action),
            )
    }
}

pub(crate) fn is_activate_key(event: &KeyDownEvent) -> bool {
    !event.keystroke.modifiers.modified()
        && matches!(event.keystroke.key.as_str(), "enter" | "space")
}

pub(crate) fn h_flex() -> Div {
    div().flex().flex_row().items_center()
}

pub(crate) fn v_flex() -> Div {
    div().flex().flex_col()
}

pub(crate) fn surface_group(cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .rounded(theme.radius)
        .bg(theme.group_box)
        .border_1()
        .border_color(theme.border)
        .overflow_hidden()
}

pub(crate) fn hint(cx: &App, label: impl Into<SharedString>) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(label.into())
}

pub(crate) fn section_title(cx: &App, text: &'static str) -> Div {
    div()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (title, _, _) = self.page.info();
        let dirty = self.saved != self.draft;
        let can_undo = !self.history.is_empty();
        let provider_error = self.draft.provider.valid().err();
        let is_error = self.load_error.is_some()
            || provider_error.is_some()
            || self.message.starts_with("Couldn’t");

        let status = if let Some(reason) = self.load_error {
            reason.to_string()
        } else if let Some(err) = provider_error {
            err.to_string()
        } else if self.saving {
            "Saving…".into()
        } else if dirty && !self.message.starts_with("Couldn’t") {
            "Unsaved changes".into()
        } else {
            self.message.clone()
        };

        let mut body = v_flex().w_full().max_w(rems(45.)).mx_auto().gap_5();
        if let Some(err) = self.load_error {
            body = body.child(
                Alert::error("config-load-error", err)
                    .title("Couldn’t load config.toml")
                    .visible(true),
            );
        }
        body = body.child(self.page_content(cx));

        let header = h_flex()
            .h(rems(3.25))
            .flex_none()
            .px_6()
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
            .child(
                div()
                    .flex_1()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.foreground)
                    .child(title),
            )
            .child(
                Button::new("close-settings")
                    .ghost()
                    .small()
                    .icon(Icon::new(IconName::X))
                    .accessibility_label("Close settings")
                    .tooltip("Close")
                    .on_click(|_, window, _| window.remove_window()),
            );

        let show_footer = dirty || self.saving || can_undo || !status.is_empty();
        let footer = h_flex()
            .flex_none()
            .h(rems(3.25))
            .gap_2()
            .px_6()
            .border_t_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .text_xs()
                    .text_color(if is_error {
                        theme.danger
                    } else if dirty {
                        theme.warning
                    } else {
                        theme.muted_foreground
                    })
                    .child(status),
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
            })
            .child(
                Button::new("apply-settings")
                    .primary()
                    .small()
                    .label("Apply")
                    .tooltip("Save and reload (Ctrl+S)")
                    .disabled(
                        !dirty
                            || self.saving
                            || self.load_error.is_some()
                            || provider_error.is_some(),
                    )
                    .on_click(cx.listener(|s, _, _, cx| s.apply(cx))),
            );

        let content = v_flex()
            .id(("page", self.page as usize))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_6()
            .pt_1()
            .pb_8()
            .child(body);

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
            .on_action(cx.listener(|s, _: &ClearSearch, window, cx| {
                if !s.search.read(cx).value().is_empty() {
                    s.search
                        .update(cx, |input, cx| input.set_value("", window, cx));
                    s.root_focus.focus(window, cx);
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
            theme::apply_graphite(cx);
            cx.bind_keys([
                KeyBinding::new("ctrl-k", FocusSearch, Some("DroppySettings")),
                KeyBinding::new("ctrl-s", ApplySettings, Some("DroppySettings")),
                KeyBinding::new("ctrl-z", UndoChange, Some("DroppySettings")),
                KeyBinding::new("escape", ClearSearch, Some("DroppySettings")),
            ]);
            let bounds = Bounds::centered(None, size(px(1000.), px(660.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(760.), px(540.))),
                app_id: Some("droppy-settings".into()),
                titlebar: Some(TitlebarOptions {
                    title: Some("droppy settings".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| Settings::new(window, cx))
            })
            .detach_and_log_err(cx);
        });
}
