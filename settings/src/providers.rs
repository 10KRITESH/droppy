use super::*;
use crate::{
    config::{
        ProviderConfig, ProviderKind, validate_endpoint_url, validate_key_name,
        validate_provider_model,
    },
    diagnostics::resolve_user_cli,
    pages::{divider, row_item},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProviderField {
    Endpoint,
    Model,
    KeyName,
}

pub(crate) struct ProvidersState {
    pub endpoint: Entity<InputState>,
    pub model: Entity<InputState>,
    pub key_name: Entity<InputState>,
    pub api_key: Entity<InputState>,
    pub key_state: Option<preview::KeyState>,
    pub key_status_for: Option<String>,
    pub checking_key: bool,
    pub key_busy: bool,
    pub key_message: Option<(bool, String)>,
    pub ollama_models: Vec<String>,
    pub detecting_models: bool,
    pub models_error: Option<String>,
    pub testing: bool,
    pub test_result: Option<(bool, String)>,
    pub syncing_inputs: bool,
    pub last_field_undo: Option<ProviderField>,
    scan: Option<Task<()>>,
    pub binary_paths: Vec<(&'static str, Option<String>)>,
    drafts: Vec<(ProviderKind, ProviderConfig)>,
}

fn model_placeholder(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::Ollama => "e.g. qwen3:4b-instruct",
        ProviderKind::OpenAiCompat => "e.g. gpt-4o-mini",
        ProviderKind::Anthropic => "e.g. claude-sonnet-4-20250514",
        ProviderKind::Pi => "e.g. openai/gpt-4o-mini",
        _ => "Default CLI model",
    }
}

fn capability_tag(kind: ProviderKind) -> &'static str {
    if kind.is_local_default() {
        "Local"
    } else if kind.supports_approvals() {
        "Approvals"
    } else if kind.binary_name().is_some() {
        "CLI"
    } else {
        "API"
    }
}

fn scan_binaries() -> Vec<(&'static str, Option<String>)> {
    ProviderKind::ALL
        .iter()
        .filter_map(|k| k.binary_name())
        .map(|bin| (bin, resolve_user_cli(bin).map(|p| p.display().to_string())))
        .collect()
}

fn optional_trimmed(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn capability_cell(cx: &App, label: &'static str, supported: bool) -> Div {
    let theme = cx.theme();
    v_flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .justify_center()
        .gap_1()
        .py_3()
        .px_2()
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(label),
        )
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(if supported {
                    theme.foreground
                } else {
                    theme.muted_foreground
                })
                .child(if supported { "Yes" } else { "No" }),
        )
}

impl ProvidersState {
    pub(crate) fn new(
        initial: &ProviderConfig,
        window: &mut Window,
        cx: &mut Context<Settings>,
        subscriptions: &mut Vec<Subscription>,
    ) -> Self {
        let ep_val = initial.endpoint.clone().unwrap_or_default();
        let ep_ph = initial.active.default_endpoint().unwrap_or("https://...");
        let endpoint = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder(ep_ph);
            if !ep_val.is_empty() {
                s.set_value(ep_val, window, cx);
            }
            s
        });

        let model_val = initial.model.clone().unwrap_or_default();
        let model_ph = model_placeholder(initial.active);
        let model = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder(model_ph);
            if !model_val.is_empty() {
                s.set_value(model_val, window, cx);
            }
            s
        });

        let key_val = initial.key_name.clone().unwrap_or_default();
        let key_ph = initial.active.default_key_name().unwrap_or("Key name");
        let key_name = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder(key_ph);
            if !key_val.is_empty() {
                s.set_value(key_val, window, cx);
            }
            s
        });

        let api_key = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Paste API key")
        });

        subscriptions.push(
            cx.subscribe(
                &endpoint,
                |this, entity, event: &InputEvent, cx| match event {
                    InputEvent::Change => {
                        if this.providers.syncing_inputs {
                            return;
                        }
                        let next = optional_trimmed(&entity.read(cx).value());
                        if next != this.draft.provider.endpoint {
                            if this.providers.last_field_undo != Some(ProviderField::Endpoint) {
                                this.push_undo();
                                this.providers.last_field_undo = Some(ProviderField::Endpoint);
                            }
                            this.draft.provider.endpoint = next;
                            this.providers.test_result = None;
                            this.providers.ollama_models.clear();
                            this.providers.models_error = None;
                        }
                        cx.notify();
                    }
                    InputEvent::Blur
                        if this.providers.last_field_undo == Some(ProviderField::Endpoint) =>
                    {
                        this.providers.last_field_undo = None;
                    }
                    _ => {}
                },
            ),
        );

        subscriptions.push(cx.subscribe(
            &model,
            |this, entity, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    if this.providers.syncing_inputs {
                        return;
                    }
                    let next = optional_trimmed(&entity.read(cx).value());
                    if next != this.draft.provider.model {
                        if this.providers.last_field_undo != Some(ProviderField::Model) {
                            this.push_undo();
                            this.providers.last_field_undo = Some(ProviderField::Model);
                        }
                        this.draft.provider.model = next;
                        this.providers.test_result = None;
                    }
                    cx.notify();
                }
                InputEvent::Blur
                    if this.providers.last_field_undo == Some(ProviderField::Model) =>
                {
                    this.providers.last_field_undo = None;
                }
                _ => {}
            },
        ));

        subscriptions.push(
            cx.subscribe(
                &key_name,
                |this, entity, event: &InputEvent, cx| match event {
                    InputEvent::Change => {
                        if this.providers.syncing_inputs {
                            return;
                        }
                        let next = optional_trimmed(&entity.read(cx).value());
                        if next != this.draft.provider.key_name {
                            if this.providers.last_field_undo != Some(ProviderField::KeyName) {
                                this.push_undo();
                                this.providers.last_field_undo = Some(ProviderField::KeyName);
                            }
                            this.draft.provider.key_name = next;
                            this.providers.key_state = None;
                            this.providers.key_status_for = None;
                            this.providers.key_message = None;
                            this.providers.test_result = None;
                        }
                        cx.notify();
                    }
                    InputEvent::Blur => {
                        if this.providers.last_field_undo == Some(ProviderField::KeyName) {
                            this.providers.last_field_undo = None;
                        }
                        if this.draft.provider.active.supports_key()
                            && let Some(name) = this.draft.provider.effective_key_name()
                            && validate_key_name(name).is_ok()
                            && this.providers.key_status_for.as_deref() != Some(name)
                        {
                            this.check_key_status(cx);
                        }
                    }
                    _ => {}
                },
            ),
        );

        subscriptions.push(cx.subscribe(&api_key, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        }));

        Self {
            endpoint,
            model,
            key_name,
            api_key,
            key_state: None,
            key_status_for: None,
            checking_key: false,
            key_busy: false,
            key_message: None,
            ollama_models: Vec::new(),
            detecting_models: false,
            models_error: None,
            testing: false,
            test_result: None,
            syncing_inputs: false,
            last_field_undo: None,
            scan: None,
            binary_paths: Vec::new(),
            drafts: Vec::new(),
        }
    }

    fn binary_path(&self, name: &str) -> Option<&str> {
        self.binary_paths
            .iter()
            .find(|(bin, _)| *bin == name)
            .and_then(|(_, path)| path.as_deref())
    }
}

impl Settings {
    pub(super) fn refresh_binaries(&mut self, cx: &mut Context<Self>) {
        self.providers.scan = Some(cx.spawn(async move |this, cx| {
            let paths = cx
                .background_executor()
                .spawn(async { scan_binaries() })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.providers.binary_paths = paths;
                s.providers.scan = None;
                cx.notify();
            });
        }));
    }

    pub(crate) fn sync_provider_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cfg = self.draft.provider.clone();
        self.providers.syncing_inputs = true;
        self.providers.last_field_undo = None;

        let ep_val = cfg.endpoint.unwrap_or_default();
        let ep_ph = cfg.active.default_endpoint().unwrap_or("https://...");
        self.providers.endpoint.update(cx, |s, cx| {
            s.set_placeholder(ep_ph, window, cx);
            s.set_value(ep_val, window, cx);
        });

        let model_val = cfg.model.unwrap_or_default();
        let model_ph = model_placeholder(cfg.active);
        self.providers.model.update(cx, |s, cx| {
            s.set_placeholder(model_ph, window, cx);
            s.set_value(model_val, window, cx);
        });

        let key_val = cfg.key_name.unwrap_or_default();
        let key_ph = cfg.active.default_key_name().unwrap_or("Key name");
        self.providers.key_name.update(cx, |s, cx| {
            s.set_placeholder(key_ph, window, cx);
            s.set_value(key_val, window, cx);
        });

        self.providers.api_key.update(cx, |s, cx| {
            s.set_value("", window, cx);
        });

        self.providers.syncing_inputs = false;

        if self.providers.key_status_for.as_deref() != self.draft.provider.effective_key_name() {
            self.providers.key_state = None;
            self.providers.key_status_for = None;
            self.providers.key_message = None;
        }
    }

    pub(super) fn select_provider(
        &mut self,
        kind: ProviderKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.draft.provider.active == kind {
            return;
        }
        self.push_undo();
        let prev = self.draft.provider.clone();
        if let Some((_, slot)) = self
            .providers
            .drafts
            .iter_mut()
            .find(|(k, _)| *k == prev.active)
        {
            *slot = prev;
        } else {
            self.providers.drafts.push((prev.active, prev));
        }
        let restored = self
            .providers
            .drafts
            .iter()
            .find(|(k, _)| *k == kind)
            .map(|(_, cfg)| cfg.clone());
        self.draft.provider = restored.unwrap_or(ProviderConfig {
            active: kind,
            endpoint: None,
            model: None,
            key_name: None,
            env_fallback: false,
        });
        self.clear_key_confirm = false;
        self.providers.test_result = None;
        self.providers.ollama_models.clear();
        self.providers.models_error = None;
        self.providers.key_state = None;
        self.providers.key_status_for = None;
        self.providers.key_message = None;
        self.sync_provider_inputs(window, cx);
        if kind.supports_key() {
            self.check_key_status(cx);
        }
        cx.notify();
    }

    pub(crate) fn check_key_status(&mut self, cx: &mut Context<Self>) {
        if !self.draft.provider.active.supports_key() || self.providers.checking_key {
            return;
        }
        let Some(name) = self.draft.provider.effective_key_name().map(str::to_owned) else {
            return;
        };
        if validate_key_name(&name).is_err() {
            self.providers.key_state = None;
            self.providers.key_status_for = None;
            return;
        }
        self.providers.checking_key = true;
        let query_name = name.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result =
                crate::subproc::spawn_blocking(move || preview::key_status(&query_name)).await;
            let _ = this.update(cx, |s, cx| {
                s.providers.checking_key = false;
                if s.draft.provider.effective_key_name() != Some(name.as_str()) {
                    s.check_key_status(cx);
                    cx.notify();
                    return;
                }
                match result {
                    Ok(state) => {
                        s.providers.key_state = Some(state);
                        s.providers.key_status_for = Some(name);
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        s.providers.key_state =
                            Some(if msg.to_ascii_lowercase().contains("timed out") {
                                preview::KeyState::Timeout
                            } else {
                                preview::KeyState::Unavailable
                            });
                        s.providers.key_status_for = Some(name);
                        s.providers.key_message = Some((false, msg));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_provider_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.providers.key_busy {
            return;
        }
        let Some(key_name) = self.draft.provider.effective_key_name().map(str::to_owned) else {
            return;
        };
        if let Err(err) = validate_key_name(&key_name) {
            self.providers.key_message = Some((false, err.into()));
            cx.notify();
            return;
        }
        let raw_bytes = zeroize::Zeroizing::new(
            self.providers
                .api_key
                .read(cx)
                .value()
                .to_string()
                .into_bytes(),
        );
        let trimmed_slice = raw_bytes.trim_ascii();
        if trimmed_slice.is_empty() {
            return;
        }
        let Ok(trimmed_str) = std::str::from_utf8(trimmed_slice) else {
            self.providers.key_message = Some((false, "API key must be valid UTF-8".into()));
            cx.notify();
            return;
        };
        let mut trimmed_vec = zeroize::Zeroizing::new(Vec::with_capacity(trimmed_str.len()));
        trimmed_vec.extend_from_slice(trimmed_str.as_bytes());
        let trimmed = zeroize::Zeroizing::new(
            String::from_utf8(std::mem::take(&mut *trimmed_vec)).expect("validated utf-8"),
        );
        drop(raw_bytes);
        let submitted_secret = zeroize::Zeroizing::new((*trimmed).clone());
        self.providers.key_busy = true;
        self.providers.key_message = None;
        let store_name = key_name.clone();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = crate::subproc::spawn_blocking(move || {
                preview::key_store(&store_name, trimmed.as_str())
            })
            .await;
            let _ = this.update_in(cx, |s, window, cx| {
                s.providers.key_busy = false;
                let same_key = s.draft.provider.effective_key_name() == Some(key_name.as_str());
                match result {
                    Ok((true, msg)) => {
                        let current_matches = {
                            let cur = zeroize::Zeroizing::new(
                                s.providers
                                    .api_key
                                    .read(cx)
                                    .value()
                                    .to_string()
                                    .into_bytes(),
                            );
                            cur.trim_ascii() == submitted_secret.as_bytes()
                        };
                        if same_key && current_matches {
                            s.providers
                                .api_key
                                .update(cx, |input, cx| input.set_value("", window, cx));
                        }
                        if same_key {
                            s.providers.key_state = Some(preview::KeyState::Configured);
                            s.providers.key_status_for = Some(key_name);
                            s.providers.key_message = Some((
                                true,
                                if msg.is_empty() {
                                    "Saved to OS keyring".into()
                                } else {
                                    msg
                                },
                            ));
                        }
                    }
                    Ok((false, msg)) => {
                        if same_key {
                            s.providers.key_message = Some((
                                false,
                                if msg.is_empty() {
                                    "Couldn’t store key".into()
                                } else {
                                    msg
                                },
                            ));
                        }
                    }
                    Err(err) => {
                        if same_key {
                            s.providers.key_message = Some((false, err.to_string()));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn clear_provider_key(&mut self, cx: &mut Context<Self>) {
        if self.providers.key_busy {
            return;
        }
        let Some(key_name) = self.draft.provider.effective_key_name().map(str::to_owned) else {
            return;
        };
        if let Err(err) = validate_key_name(&key_name) {
            self.providers.key_message = Some((false, err.into()));
            cx.notify();
            return;
        }
        self.providers.key_busy = true;
        self.providers.key_message = None;
        let clear_name = key_name.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result =
                crate::subproc::spawn_blocking(move || preview::key_clear(&clear_name)).await;
            let _ = this.update(cx, |s, cx| {
                s.providers.key_busy = false;
                let same_key = s.draft.provider.effective_key_name() == Some(key_name.as_str());
                match result {
                    Ok((true, msg)) => {
                        if same_key {
                            s.providers.key_state = Some(preview::KeyState::Absent);
                            s.providers.key_status_for = Some(key_name);
                            s.providers.key_message = Some((
                                true,
                                if msg.is_empty() {
                                    "Removed from OS keyring".into()
                                } else {
                                    msg
                                },
                            ));
                        }
                    }
                    Ok((false, msg)) => {
                        if same_key {
                            s.providers.key_message = Some((
                                false,
                                if msg.is_empty() {
                                    "Couldn’t clear key".into()
                                } else {
                                    msg
                                },
                            ));
                        }
                    }
                    Err(err) => {
                        if same_key {
                            s.providers.key_message = Some((false, err.to_string()));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn detect_ollama_models(&mut self, cx: &mut Context<Self>) {
        if self.providers.detecting_models {
            return;
        }
        let endpoint = self.draft.provider.effective_endpoint();
        if let Some(ep) = endpoint.as_deref()
            && let Err(err) = validate_endpoint_url(ep)
        {
            self.providers.models_error = Some(err.into());
            cx.notify();
            return;
        }
        self.providers.detecting_models = true;
        self.providers.models_error = None;
        let endpoint_check = endpoint.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result =
                crate::subproc::spawn_blocking(move || preview::ollama_models(endpoint.as_deref()))
                    .await;
            let _ = this.update(cx, |s, cx| {
                s.providers.detecting_models = false;
                if s.draft.provider.active != ProviderKind::Ollama
                    || s.draft.provider.effective_endpoint() != endpoint_check
                {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(models) => {
                        if models.is_empty() {
                            s.providers.models_error =
                                Some("No models found on this Ollama endpoint.".into());
                        }
                        s.providers.ollama_models = models;
                    }
                    Err(err) => {
                        s.providers.ollama_models.clear();
                        s.providers.models_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn test_provider_connection(&mut self, cx: &mut Context<Self>) {
        if self.providers.testing {
            return;
        }
        if let Err(err) = self.draft.provider.valid() {
            self.providers.test_result = Some((false, err.into()));
            cx.notify();
            return;
        }
        if self.draft.provider.active.needs_endpoint()
            && let Some(ep) = self.draft.provider.effective_endpoint()
            && let Err(err) = validate_endpoint_url(&ep)
        {
            self.providers.test_result = Some((false, err.into()));
            cx.notify();
            return;
        }
        let snapshot = self.draft.provider.clone();
        let snapshot_check = snapshot.clone();
        self.providers.testing = true;
        self.providers.test_result = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result =
                crate::subproc::spawn_blocking(move || preview::test_provider(&snapshot)).await;
            let _ = this.update(cx, |s, cx| {
                s.providers.testing = false;
                if s.draft.provider != snapshot_check {
                    cx.notify();
                    return;
                }
                s.providers.test_result = Some(match result {
                    Ok((ok, msg)) => (
                        ok,
                        if msg.is_empty() {
                            if ok {
                                "Connection succeeded".into()
                            } else {
                                "Connection failed".into()
                            }
                        } else {
                            msg
                        },
                    ),
                    Err(err) => (false, err.to_string()),
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn providers_page(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let cfg = &self.draft.provider;
        let active = cfg.active;

        let endpoint_error = cfg
            .endpoint
            .as_deref()
            .and_then(|ep| validate_endpoint_url(ep).err());
        let model_error = cfg
            .model
            .as_deref()
            .and_then(|m| validate_provider_model(m).err());
        let key_name_error = cfg
            .key_name
            .as_deref()
            .and_then(|k| validate_key_name(k).err());
        let effective_key_error = cfg
            .effective_key_name()
            .and_then(|k| validate_key_name(k).err());

        // 1. Provider picker
        let mut picker = h_flex().gap_2().flex_wrap();
        for (idx, kind) in ProviderKind::ALL.into_iter().enumerate() {
            let selected = active == kind;
            picker = picker.child(
                choice(h_flex(), ("provider-kind", idx), kind.label(), selected, cx)
                    .gap_2()
                    .h_9()
                    .px_3()
                    .text_color(if selected {
                        theme.foreground
                    } else {
                        theme.muted_foreground
                    })
                    .child(
                        div()
                            .text_sm()
                            .when(selected, |d| d.font_weight(FontWeight::MEDIUM))
                            .child(kind.label()),
                    )
                    .child(
                        Tag::secondary()
                            .outline()
                            .small()
                            .child(capability_tag(kind)),
                    )
                    .on_key_down(cx.listener(move |s, event: &KeyDownEvent, window, cx| {
                        if group_key(event, idx, ProviderKind::ALL.len(), window, cx) {
                            cx.stop_propagation();
                            s.select_provider(kind, window, cx);
                        }
                    }))
                    .on_click(cx.listener(move |s, _, window, cx| {
                        s.select_provider(kind, window, cx);
                    })),
            );
        }

        // 2. Connection card
        let mut conn = SurfaceGroup::new();
        if let Some(bin) = active.binary_name() {
            let found = self.providers.binary_path(bin);
            let status_tag = if self.providers.scan.is_some() {
                Tag::secondary().outline().small().child("Checking…")
            } else if found.is_some() {
                Tag::success().outline().small().child("Installed")
            } else {
                Tag::warning().outline().small().child("Missing")
            };
            let desc = if self.providers.scan.is_some() {
                div().text_xs().child(bin)
            } else if let Some(path) = found {
                div()
                    .text_xs()
                    .font_family(theme.mono_font_family.clone())
                    .text_color(theme.muted_foreground)
                    .overflow_hidden()
                    .truncate()
                    .child(path.to_owned())
            } else {
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "Install {bin} in PATH, ~/.local/bin, or ~/.npm-global/bin."
                    ))
            };
            conn = conn.child(
                form_row()
                    .child(
                        v_flex()
                            .gap_0p5()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.foreground)
                                    .child(format!("{bin} binary")),
                            )
                            .child(desc),
                    )
                    .child(status_tag),
            );
        } else {
            conn = conn.child(row_item(
                cx,
                "Transport",
                Some("Calls the configured HTTP endpoint directly."),
                Tag::secondary().outline().small().child("HTTP"),
            ));
        }

        if active.needs_endpoint() {
            let default_ep = active.default_endpoint().unwrap_or("https://...");
            conn = conn.child(divider(cx)).child(
                v_flex()
                    .px_4()
                    .py_2p5()
                    .gap_2()
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_4()
                            .child(
                                v_flex()
                                    .gap_0p5()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.foreground)
                                            .child("Endpoint URL"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(format!("Blank uses {default_ep}.")),
                                    ),
                            )
                            .child(
                                div()
                                    .w(rems(19.))
                                    .flex_none()
                                    .child(Input::new(&self.providers.endpoint).cleanable(true)),
                            ),
                    )
                    .when_some(endpoint_error, |d, err| {
                        d.child(div().text_xs().text_color(theme.danger).child(err))
                    }),
            );
        }

        conn = conn.child(divider(cx));
        if active == ProviderKind::Agy {
            let active_model = self.overlay.status.as_ref().and_then(|s| match s.provider {
                Some(ProviderKind::Agy) => s.model.as_deref(),
                Some(_) => None,
                None => s.model.as_deref().filter(|m| *m != "default"),
            });
            let desc = if active_model.is_some() {
                "Change models inside droppy with Ctrl+M."
            } else {
                "AGY uses the in-overlay Ctrl+M model picker."
            };
            let right = match active_model {
                Some(m) => div()
                    .text_xs()
                    .font_family(theme.mono_font_family.clone())
                    .text_color(theme.muted_foreground)
                    .child(m.to_owned()),
                None => div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Ctrl+M"),
            };
            conn = conn.child(row_item(cx, "Model", Some(desc), right));
        } else {
            let mut model_section = v_flex()
                .px_4()
                .py_2p5()
                .gap_2()
                .child(
                    h_flex()
                        .justify_between()
                        .gap_4()
                        .child(
                            v_flex()
                                .gap_0p5()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.foreground)
                                        .child("Model"),
                                )
                                .child(div().text_xs().text_color(theme.muted_foreground).child(
                                    if active == ProviderKind::Ollama {
                                        "Model name pulled in Ollama."
                                    } else {
                                        "Optional override for the provider default."
                                    },
                                )),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .flex_none()
                                .child(
                                    div()
                                        .w(rems(13.5))
                                        .child(Input::new(&self.providers.model).cleanable(true)),
                                )
                                .when(active == ProviderKind::Ollama, |d| {
                                    d.child(
                                        Button::new("detect-ollama-models")
                                            .outline()
                                            .small()
                                            .label(if self.providers.detecting_models {
                                                "Detecting…"
                                            } else {
                                                "Detect models"
                                            })
                                            .disabled(
                                                self.providers.detecting_models
                                                    || endpoint_error.is_some(),
                                            )
                                            .on_click(cx.listener(|s, _, _, cx| {
                                                s.detect_ollama_models(cx);
                                            })),
                                    )
                                }),
                        ),
                )
                .when_some(model_error, |d, err| {
                    d.child(div().text_xs().text_color(theme.danger).child(err))
                });

            if active == ProviderKind::Ollama && !self.providers.ollama_models.is_empty() {
                let current_model = cfg.model.as_deref().unwrap_or("");
                let mut pills = h_flex().gap_1p5().flex_wrap().pt_1();
                for name in &self.providers.ollama_models {
                    let chosen = current_model == name;
                    let model_owned = name.clone();
                    pills = pills.child(
                        Button::new(row_id("ollama-model", name, 0))
                            .xsmall()
                            .label(name.clone())
                            .when(chosen, |b| b.secondary())
                            .when(!chosen, |b| b.outline())
                            .on_click(cx.listener(move |s, _, window, cx| {
                                if s.draft.provider.model.as_deref() == Some(model_owned.as_str()) {
                                    return;
                                }
                                s.push_undo();
                                s.draft.provider.model = Some(model_owned.clone());
                                s.providers.syncing_inputs = true;
                                s.providers.model.update(cx, |input, cx| {
                                    input.set_value(model_owned.clone(), window, cx);
                                });
                                s.providers.syncing_inputs = false;
                                s.providers.test_result = None;
                                cx.notify();
                            })),
                    );
                }
                model_section = model_section.child(pills);
            }
            if active == ProviderKind::Ollama
                && let Some(err) = &self.providers.models_error
            {
                model_section = model_section
                    .child(div().text_xs().text_color(theme.warning).child(err.clone()));
            }
            conn = conn.child(model_section);
        }

        // 3. Credentials / API key + Env fallback
        let has_creds = active.supports_key() || active.env_var_name().is_some();
        let creds_section = has_creds.then(|| {
            let mut card = SurfaceGroup::new();
            let mut added_row = false;

            if active.supports_key() {
                added_row = true;
                let default_key = active.default_key_name().unwrap_or("key");
                let has_secret_input = !self.providers.api_key.read(cx).value().trim().is_empty();
                let key_status_tag = if self.providers.checking_key {
                    Tag::secondary().outline().small().child("Checking…")
                } else {
                    match self.providers.key_state {
                        Some(preview::KeyState::Configured) => {
                            Tag::success().outline().small().child("Configured")
                        }
                        Some(preview::KeyState::Absent) => {
                            Tag::secondary().outline().small().child("Not set")
                        }
                        Some(preview::KeyState::Unavailable) => {
                            Tag::warning().outline().small().child("Keyring unavailable")
                        }
                        Some(preview::KeyState::Timeout) => {
                            Tag::warning().outline().small().child("Keyring timed out")
                        }
                        None => Tag::secondary().outline().small().child("Unknown"),
                    }
                };
                let key_busy = self.providers.key_busy || self.providers.checking_key;
                let can_save = has_secret_input && effective_key_error.is_none() && !key_busy;
                let can_clear = effective_key_error.is_none()
                    && !key_busy
                    && self.providers.key_state == Some(preview::KeyState::Configured);

                card = card
                    .child(
                        v_flex()
                            .px_4()
                            .py_2p5()
                            .gap_2()
                            .child(
                                h_flex()
                                    .justify_between()
                                    .gap_4()
                                    .child(
                                        v_flex()
                                            .gap_0p5()
                                            .flex_1()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme.foreground)
                                                    .child("Keyring entry"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme.muted_foreground)
                                                    .child(format!(
                                                        "Entry identifier only (blank uses {default_key})."
                                                    )),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .flex_none()
                                            .child(
                                                div().w(rems(11.)).child(
                                                    Input::new(&self.providers.key_name)
                                                        .cleanable(true),
                                                ),
                                            )
                                            .child(key_status_tag)
                                            .child(
                                                Button::new("refresh-key-status")
                                                    .ghost()
                                                    .xsmall()
                                                    .icon(Icon::new(IconName::RefreshCw).small())
                                                    .accessibility_label("Check keyring status")
                                                    .tooltip("Check status")
                                                    .disabled(
                                                        self.providers.checking_key
                                                            || effective_key_error.is_some(),
                                                    )
                                                    .on_click(cx.listener(|s, _, _, cx| {
                                                        s.check_key_status(cx);
                                                    })),
                                            ),
                                    ),
                            )
                            .when_some(key_name_error, |d, err| {
                                d.child(div().text_xs().text_color(theme.danger).child(err))
                            }),
                    )
                    .child(divider(cx))
                    .child(
                        v_flex()
                            .px_4()
                            .py_2p5()
                            .gap_2()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        div().flex_1().child(
                                            Input::new(&self.providers.api_key)
                                                .mask_toggle(),
                                        ),
                                    )
                                    .child(
                                        Button::new("save-provider-key")
                                            .outline()
                                            .small()
                                            .label(if self.providers.key_busy {
                                                "Saving…"
                                            } else {
                                                "Save key"
                                            })
                                            .disabled(!can_save)
                                            .on_click(cx.listener(|s, _, window, cx| {
                                                s.save_provider_key(window, cx);
                                            })),
                                    )
                                    .child(if self.clear_key_confirm {
                                        h_flex()
                                            .gap_1()
                                            .child(
                                                Button::new("cancel-clear-key")
                                                    .ghost()
                                                    .small()
                                                    .label("Cancel")
                                                    .accessibility_label("Cancel clearing API key")
                                                    .on_click(cx.listener(|s, _, _, cx| {
                                                        s.clear_key_confirm = false;
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                Button::new("confirm-clear-key")
                                                    .danger()
                                                    .small()
                                                    .label(format!(
                                                        "Delete key \"{}\"",
                                                        self.draft
                                                            .provider
                                                            .effective_key_name()
                                                            .unwrap_or("key")
                                                    ))
                                                    .accessibility_label("Confirm deleting API key")
                                                    .disabled(!can_clear)
                                                    .on_click(cx.listener(|s, _, _, cx| {
                                                        s.clear_key_confirm = false;
                                                        s.clear_provider_key(cx);
                                                    })),
                                            )
                                    } else {
                                        h_flex().child(
                                            Button::new("clear-provider-key")
                                                .ghost()
                                                .small()
                                                .label("Clear key")
                                                .accessibility_label("Clear saved API key")
                                                .disabled(!can_clear)
                                                .on_click(cx.listener(|s, _, _, cx| {
                                                    s.clear_key_confirm = true;
                                                    cx.notify();
                                                })),
                                        )
                                    }),
                            )
                            .child(hint(
                                cx,
                                "Stored in your OS keyring via secret-tool. Never written to config.toml.",
                            ))
                            .when_some(self.providers.key_message.as_ref(), |d, (ok, msg)| {
                                d.child(
                                    div()
                                        .text_xs()
                                        .text_color(if *ok {
                                            theme.success
                                        } else {
                                            theme.danger
                                        })
                                        .child(msg.clone()),
                                )
                            }),
                    );
            }

            if let Some(env_var) = active.env_var_name() {
                if added_row {
                    card = card.child(divider(cx));
                }
                let desc = if active.supports_key() {
                    format!("If no keyring entry is set, read {env_var} from the environment.")
                } else {
                    format!(
                        "Allow reading {env_var} from the environment when invoking {}.",
                        active.binary_name().unwrap_or(active.label())
                    )
                };
                card = card.child(
                    form_row()
                        .child(
                            v_flex()
                                .gap_0p5()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.foreground)
                                        .child("Environment fallback"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(desc),
                                ),
                        )
                        .child(
                            Switch::new("provider-env-fallback")
                                .accessibility_label("Environment fallback")
                                .checked(cfg.env_fallback)
                                .on_change(cx.listener(|s, v: &bool, _, cx| {
                                    s.push_undo();
                                    s.draft.provider.env_fallback = *v;
                                    s.providers.test_result = None;
                                    cx.notify();
                                })),
                        ),
                );
            }

            v_flex()
                .gap_2()
                .child(SectionHeader::new(if active.supports_key() { "API key" } else { "Authentication" }))
                .child(card)
        });

        // 4. Test connection bar
        let invalid_config = cfg.valid().is_err();
        let check_label = if active.binary_name().is_some() {
            "Check installation"
        } else {
            "Test connection"
        };
        let test_card = SurfaceGroup::new().child(
            v_flex()
                .px_4()
                .py_2p5()
                .gap_2()
                .child(
                    h_flex()
                        .justify_between()
                        .gap_4()
                        .child(
                            v_flex()
                                .gap_0p5()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.foreground)
                                        .child(check_label),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("Checks the current draft settings without saving."),
                                ),
                        )
                        .child(
                            Button::new("test-provider")
                                .outline()
                                .small()
                                .label(if self.providers.testing {
                                    if active.binary_name().is_some() {
                                        "Checking…"
                                    } else {
                                        "Testing…"
                                    }
                                } else {
                                    check_label
                                })
                                .disabled(self.providers.testing || invalid_config)
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.test_provider_connection(cx);
                                })),
                        ),
                )
                .when_some(self.providers.test_result.as_ref(), |d, (ok, msg)| {
                    d.child(
                        h_flex()
                            .gap_2()
                            .child(if *ok {
                                Tag::success().outline().small().child("Check passed")
                            } else {
                                Tag::danger().outline().small().child("Failed")
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(if *ok { theme.foreground } else { theme.danger })
                                    .child(msg.clone()),
                            ),
                    )
                }),
        );

        // 5. Capabilities honest summary strip
        let vsep = || {
            div()
                .w(px(theme::HAIRLINE_PX))
                .self_stretch()
                .bg(theme.border)
        };
        let caps = SurfaceGroup::new().child(
            h_flex()
                .child(capability_cell(cx, "Tools", active.supports_tools()))
                .child(vsep())
                .child(capability_cell(
                    cx,
                    "Approvals",
                    active.supports_approvals(),
                ))
                .child(vsep())
                .child(capability_cell(cx, "Images", active.supports_images()))
                .child(vsep())
                .child(capability_cell(cx, "Local", cfg.is_local())),
        );

        v_flex()
            .gap_5()
            .child(
                v_flex()
                    .gap_2()
                    .child(SectionHeader::new("Provider"))
                    .child(picker),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(SectionHeader::new("Connection"))
                    .child(conn),
            )
            .when_some(creds_section, |d, section| d.child(section))
            .child(test_card)
            .child(
                v_flex()
                    .gap_2()
                    .child(SectionHeader::new("Capabilities"))
                    .child(caps),
            )
    }
}
