use super::*;
use crate::config::PiLocal;
use anyhow::{Context as _, Result, ensure};
use serde_json::{Value, json};
use std::process::Command;

// The OpenAI adapter ignores num_ctx. Prepare a separate Ollama manifest only
// on explicit request. The source weights are shared and never rewritten.
fn ollama(path: &str, body: Value) -> Result<Value> {
    let mut cmd = Command::new(
        crate::diagnostics::resolve_executable("curl")
            .context("Install curl to manage local profiles.")?,
    );
    cmd.args([
        "-q",
        "--noproxy",
        "*",
        "-sS",
        "--max-time",
        "18",
        "-H",
        "Content-Type: application/json",
        "--data-binary",
        "@-",
    ])
    .arg(format!("http://127.0.0.1:11434/api/{path}"));
    let (status, bytes) = crate::subproc::run_bounded(
        cmd,
        Some(&serde_json::to_vec(&body)?),
        Some(1024 * 1024),
        Duration::from_secs(20),
        "Ollama took too long.",
        false,
        None,
    )?;
    ensure!(
        status.is_some_and(|s| s.success()),
        "Could not reach Ollama."
    );
    let data: Value = serde_json::from_slice(&bytes)?;
    ensure!(
        data.get("error").is_none(),
        "Ollama rejected the model or its context settings."
    );
    Ok(data)
}

fn profile(source: &str, context: u32) -> Result<String> {
    validate_provider_model(source).map_err(anyhow::Error::msg)?;
    let list = preview::ollama_models(None)?;
    ensure!(
        list.iter().any(|s| s == source),
        "Refresh models and choose an installed model."
    );
    let details = ollama("show", json!({"model":source}))?;
    ensure!(
        details.get("remote_model").is_none() && details.get("remote_host").is_none(),
        "Choose a local model."
    );
    if let Some(limit) = details["model_info"]
        .as_object()
        .and_then(|m| m.iter().find(|(k, _)| k.ends_with(".context_length")))
        .and_then(|(_, v)| v.as_u64())
    {
        ensure!(
            u64::from(context) <= limit,
            "This context exceeds the model limit."
        );
    }
    let name = format!(
        "droppy-{}:{}k",
        source.replace(['/', ':'], "-"),
        context / 1024
    );
    validate_provider_model(&name).map_err(anyhow::Error::msg)?;
    ensure!(
        !list.contains(&name),
        "Profile already exists. Select it from the model list."
    );
    let result = ollama(
        "create",
        json!({"model":name,"from":source,"parameters":{"num_ctx":context},"stream":false}),
    )?;
    ensure!(
        result["status"] == "success",
        "Ollama could not create this profile."
    );
    Ok(name)
}

impl Settings {
    fn edit_pi(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut PiLocal)) {
        let Some(mut next) = self.draft.provider.pi_local.clone() else {
            return;
        };
        change(&mut next);
        next.reply = next.reply.min(next.context / 2);
        if self.draft.provider.pi_local.as_ref() == Some(&next) {
            return;
        }
        self.push_undo();
        self.draft.provider.pi_local = Some(next);
        self.providers.test_result = None;
        self.providers.models_error = None;
        cx.notify();
    }

    fn prepare_context(&mut self, n: u32, cx: &mut Context<Self>) {
        let Some(p) = self.draft.provider.pi_local.as_ref() else {
            return;
        };
        if self.providers.detecting_models || p.model.is_empty() {
            return;
        }
        let source = p.model.clone();
        let expected = source.clone();
        self.providers.detecting_models = true;
        self.providers.models_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = crate::subproc::spawn_blocking(move || profile(&source, n)).await;
            let _ = this.update(cx, |s, cx| {
                s.providers.detecting_models = false;
                cx.notify();
                if s.draft
                    .provider
                    .pi_local
                    .as_ref()
                    .is_none_or(|p| p.model != expected)
                {
                    return;
                }
                match result {
                    Ok(name) => {
                        s.providers.ollama_models.push(name.clone());
                        s.edit_pi(cx, |p| {
                            p.model = name;
                            p.context = n;
                        });
                    }
                    Err(e) => s.providers.models_error = Some(e.to_string()),
                }
            });
        })
        .detach();
    }

    pub(super) fn pi_project_controls(&self, cx: &Context<Self>) -> Div {
        let cfg = &self.draft.provider;
        let access = cfg.pi_access();
        let enabled = access.folder.is_some();
        let desc = if enabled {
            "Each action needs approval. Results go to the chosen model. Ctrl+T changes access for one chat."
        } else {
            "Choose a default folder or press Ctrl+T in Droppy to share one for a single chat. Web access is independent."
        };
        let card = SurfaceGroup::new()
            .child(
                v_flex()
                    .p_4()
                    .gap_2()
                    .child(Input::new(&self.providers.project).cleanable(true))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(desc),
                    ),
            )
            .child(divider(cx))
            .child(row_item(
                cx,
                "Terminal",
                Some("Ask before each command. Offline, with read-only access to the selected folder."),
                Switch::new("pi-terminal")
                    .accessibility_label("Allow reviewed Pi commands")
                    .checked(access.terminal()).disabled(!enabled)
                    .on_change(cx.listener(|s, on: &bool, _, cx| {
                        if s.draft.provider.pi_project.is_some() {
                            s.push_undo();
                            s.draft.provider.pi_files_only = !*on;
                            s.providers.test_result = None;
                            cx.notify();
                        }
                    })),
            )).child(divider(cx)).child(row_item(
                cx,
                "File changes",
                Some(
                    "Ask before creating files or replacing text. Resets when the folder changes.",
                ),
                Switch::new("pi-edit")
                    .accessibility_label("Allow reviewed Pi edits")
                    .checked(cfg.pi_edit)
                    .disabled(!enabled)
                    .on_change(cx.listener(|s, on: &bool, _, cx| {
                        if s.draft.provider.pi_project.is_some() {
                            s.push_undo();
                            s.draft.provider.pi_edit = *on;
                            s.providers.test_result = None;
                            cx.notify();
                        }
                    })),
            ))
            .child(divider(cx))
            .child(row_item(
                cx,
                "Desktop tools",
                Some("Review system and window info, launching apps, clipboard text and selected screenshots. Approved results go to your model."),
                Switch::new("pi-desktop")
                    .accessibility_label("Allow reviewed desktop tools")
                    .checked(cfg.pi_desktop)
                    .on_change(cx.listener(|s, on: &bool, _, cx| {
                        s.push_undo();
                        s.draft.provider.pi_desktop = *on;
                        s.providers.test_result = None;
                        cx.notify();
                    })),
            ))
            .child(divider(cx))
            .child(row_item(
                cx,
                "Web access",
                Some(
                    "Search Bing, DuckDuckGo and Wikipedia. Ask before sending queries or reading public pages and PDFs.",
                ),
                Switch::new("pi-web")
                    .accessibility_label("Allow reviewed Pi web access")
                    .checked(cfg.pi_web)
                    .on_change(cx.listener(|s, on: &bool, _, cx| {
                        s.push_undo();
                        s.draft.provider.pi_web = *on;
                        s.providers.test_result = None;
                        cx.notify();
                    })),
            ));
        v_flex()
            .gap_2()
            .child(SectionHeader::new("Project & web tools"))
            .child(card)
    }

    pub(super) fn pi_source(&self, cx: &Context<Self>) -> Div {
        let local = self.draft.provider.pi_local.is_some();
        let mut buttons = h_flex().gap_1();
        for (label, on) in [("Pi default", false), ("Ollama", true)] {
            buttons = buttons.child(
                Button::new(label)
                    .small()
                    .label(label)
                    .when(local == on, |b| b.secondary())
                    .when(local != on, |b| b.outline())
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.draft.provider.pi_local.is_some() == on {
                            return;
                        }
                        s.push_undo();
                        s.draft.provider.pi_local = on.then(PiLocal::default);
                        s.providers.models_error = None;
                        s.providers.test_result = None;
                        s.providers.ollama_models.clear();
                        if on {
                            s.detect_ollama_models(cx);
                        }
                        cx.notify();
                    })),
            );
        }
        row_item(
            cx,
            "Model source",
            Some(if local {
                "Pi connects to Ollama on this computer."
            } else {
                "Use Pi’s configured providers."
            }),
            buttons,
        )
    }

    pub(super) fn pi_controls(&self, p: &PiLocal, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let busy = self.providers.detecting_models;
        let mut models = h_flex().flex_wrap().gap_2();
        for (idx, m) in self
            .providers
            .ollama_models
            .iter()
            .chain(std::iter::once(&p.model))
            .enumerate()
        {
            if m.is_empty()
                || (idx == self.providers.ollama_models.len()
                    && self.providers.ollama_models.contains(m))
                || m.to_ascii_lowercase().contains("cloud")
            {
                continue;
            }
            let name = m.clone();
            models = models.child(
                Button::new(("pi-model", idx))
                    .small()
                    .label(m.clone())
                    .disabled(busy)
                    .when(*m == p.model, |b| b.secondary().icon(IconName::Check))
                    .when(*m != p.model, |b| b.outline())
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.edit_pi(cx, |p| {
                            p.context = PiLocal::context_for(&name);
                            p.model = name.clone();
                        })
                    })),
            );
        }
        let mut body = v_flex().child(
            v_flex()
                .p_4()
                .gap_2()
                .child(
                    h_flex()
                        .justify_between()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child("Installed models"),
                        )
                        .child(
                            Button::new("pi-refresh")
                                .small()
                                .outline()
                                .label(if busy { "Working…" } else { "Refresh" })
                                .disabled(busy)
                                .on_click(cx.listener(|s, _, _, cx| s.detect_ollama_models(cx))),
                        ),
                )
                .child(models)
                .when_some(self.providers.models_error.clone(), |d, e| {
                    d.child(div().text_xs().text_color(theme.warning).child(e))
                }),
        );
        if p.model.is_empty() {
            return body;
        }
        let mut sizes = h_flex().gap_1().flex_wrap();
        for k in [8, 16, 32] {
            sizes = sizes.child(
                Button::new(("pi-size", k as usize))
                    .xsmall()
                    .outline()
                    .label(format!("Create {k}K"))
                    .disabled(busy)
                    .on_click(cx.listener(move |s, _, _, cx| s.prepare_context(k * 1024, cx))),
            );
        }
        body=body.child(divider(cx)).child(v_flex().p_4().gap_2()
            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(format!("Context · {}K tokens",p.context/1024)))
            .child(div().text_xs().text_color(theme.muted_foreground).child(if p.model.starts_with("droppy-"){"Select the original model to create a different context profile."}else{"Pi uses a 4K budget by default. Create a separate Ollama profile now, then Apply to use it. Profiles persist after Discard."}))
            .when(!p.model.starts_with("droppy-"),|d|d.child(sizes)));
        body = body.child(divider(cx)).child(row_item(
            cx,
            "Thinking",
            Some("Allow extra reasoning before the answer. Uses reply tokens."),
            Switch::new("pi-thinking")
                .accessibility_label("Thinking")
                .checked(p.thinking)
                .on_change(cx.listener(|s, v: &bool, _, cx| s.edit_pi(cx, |p| p.thinking = *v))),
        ));
        for (key, title, desc, current, choices) in [
            (
                "pi-reply",
                "Reply limit",
                "Maximum generated tokens.",
                p.reply,
                &[(512, "512"), (1024, "1K"), (2048, "2K"), (4096, "4K")][..],
            ),
            (
                "pi-temp",
                "Temperature",
                "Lower for precision, higher for variety.",
                u32::from(p.temperature),
                &[(0, "0"), (3, "0.3"), (7, "0.7"), (10, "1.0")][..],
            ),
            (
                "pi-top",
                "Top P",
                "Limit sampling to the most likely tokens.",
                u32::from(p.top_p),
                &[(80, "0.8"), (90, "0.9"), (95, "0.95"), (100, "1")][..],
            ),
        ] {
            let mut opts = h_flex().flex_wrap().gap_1();
            for &(n, label) in choices {
                if key == "pi-reply" && n > p.context / 2 {
                    continue;
                }
                opts = opts.child(
                    Button::new((key, n as usize))
                        .xsmall()
                        .label(label)
                        .when(current == n, |b| b.secondary())
                        .when(current != n, |b| b.outline())
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.edit_pi(cx, |p| match key {
                                "pi-reply" => p.reply = n,
                                "pi-temp" => p.temperature = n as u8,
                                _ => p.top_p = n as u8,
                            })
                        })),
                );
            }
            body = body
                .child(divider(cx))
                .child(row_item(cx, title, Some(desc), opts));
        }
        body
    }
}
