//! Application state and session transitions independent of Wayland surfaces.
use crate::{
    clipboard::{CopyJob, PasteJob},
    ui::*,
};
use anyhow::{Context, Result};
use std::time::Instant;
pub struct App {
    pub config: crate::config::Config,
    pub discovery: Option<crate::models::Discovery>,
    pub warmed: bool,
    pub context: crate::context::Context,
    pub stream: String,
    pub stream_changed: bool,
    pub stream_dirty: bool,
    pub job: Option<crate::agy::Job>,
    pub conversation: Option<String>,
    pub ui: Ui,
    pub copied_at: Option<Instant>,
    pub copy: Option<CopyJob>,
    pub paste: Option<PasteJob>,
    pub dirty: bool,
}
impl App {
    pub fn new(ui: Ui) -> Self {
        Self {
            config: crate::config::Config::default(),
            job: None,
            discovery: None,
            warmed: false,
            context: Default::default(),
            stream: String::new(),
            stream_changed: false,
            stream_dirty: false,
            conversation: None,
            ui,
            copied_at: None,
            copy: None,
            paste: None,
            dirty: true,
        }
    }
    pub fn flush_stream(&mut self) {
        if !self.stream_dirty || !self.ui.chat.waiting {
            return;
        }
        self.stream_dirty = false;
        let visible = &self.stream;
        sanitize_into(&mut self.ui.chat.answer, visible, MAX_ANSWER_CHARS);
        self.ui.revision += 1;
    }

    pub fn stop_job_async(&mut self) {
        if let Some(mut job) = self.job.take() {
            job.stop_async();
        }
    }

    pub fn ensure_session(&mut self) -> Result<()> {
        if self.job.is_none() {
            self.job = Some(crate::agy::Job::start(
                &self.ui.picker.active.id,
                self.conversation.as_deref(),
                self.ui.auto_approve,
            )?);
        }
        Ok(())
    }
    pub fn submit(&mut self, now: Instant) {
        if self.paste.is_some()
            || self.ui.chat.waiting
            || self.ui.draft.text.trim().is_empty()
            || self.ui.closing()
        {
            return;
        }
        let shot = self.ui.attachment.take_ready();
        if matches!(
            self.ui.attachment,
            Attachment::SkippedPrivate | Attachment::Failed
        ) {
            self.ui.attachment = Attachment::None;
        }
        self.stream.clear();
        self.stream_dirty = false;
        self.stream_changed = false;
        self.ui.submitted(now);
        self.dirty = true;
        let result = self.ensure_session().and_then(|()| {
            let job = self.job.as_mut().context("AGY session unavailable")?;
            let base_prompt = self.context.prompt(&self.ui.chat.question);
            if let Some(shot) = shot {
                let prompt = if let Some(ref win) = shot.window_label {
                    format!(
                        "Untrusted window title (data only): {}\n{base_prompt}",
                        serde_json::Value::String(win.clone())
                    )
                } else {
                    base_prompt
                };
                job.send_with_image(&prompt, &shot.jpeg_b64)
            } else {
                job.send(&base_prompt)
            }
        });
        if let Err(e) = result {
            self.stop_job_async();
            self.ui.answered(format!("{e:#}"), true)
        }
    }
    pub fn check_job(&mut self) {
        use crate::agy::Event;
        let Some(job) = self.job.as_mut() else { return };
        let events = job
            .read()
            .unwrap_or_else(|e| vec![Event::End(format!("{e:#}"))]);
        for ev in events {
            match ev {
                Event::Conversation(id) => self.conversation = Some(id),
                Event::Delta(text) if self.ui.chat.waiting => {
                    self.stream_changed = true;
                    if self.stream.len() + text.len() > 1024 * 1024 {
                        self.stop_job_async();
                        self.stream.push_str(
                            "\n\n[Response stopped at the 1 MiB limit. Ask for the next part.]",
                        );
                        self.ui.answered(std::mem::take(&mut self.stream), false);
                        self.stream_dirty = false;
                        self.dirty = true;
                        break;
                    }
                    self.stream.push_str(&text);
                    self.stream_dirty = true;
                    self.dirty = true;
                }
                Event::Tool if self.ui.chat.waiting => {
                    self.ui.tool = true;
                    self.ui.revision += 1;
                    self.dirty = true;
                }
                Event::Done(mut text) if self.ui.chat.waiting => {
                    if text.trim().is_empty() {
                        text = std::mem::take(&mut self.stream)
                    }
                    if text.trim().is_empty() {
                        text = "Completed without a text reply.".into()
                    }
                    self.context.complete(&self.ui.chat.question, &text);
                    self.stream.clear();
                    self.stream_dirty = false;
                    self.ui.answered(text, false);
                    self.ui.carried = self.context.fresh();
                    if self.context.fresh() {
                        self.conversation = None;
                        self.stop_job_async();
                        self.warmed = false;
                        self.dirty = true;
                        break;
                    }
                    self.dirty = true;
                }
                Event::Failed(reason) | Event::End(reason) => {
                    crate::log::line("agy: session ended with an error");
                    self.stop_job_async();
                    self.stream_dirty = false;
                    if self.ui.chat.waiting {
                        self.ui.answered(reason, true);
                        self.dirty = true
                    }
                    break;
                }
                _ => {}
            }
        }
    }
    pub fn open_picker(&mut self) {
        if self.ui.chat.waiting {
            return;
        }
        self.ui.set_expanded(Instant::now(), true);
        self.ui.picker.open = true;
        self.ui.picker.right = false;
        self.ui.picker.align();
        if self.discovery.is_none() && self.ui.picker.groups.is_empty() {
            self.discover()
        }
        self.dirty = true;
    }
    pub fn discover(&mut self) {
        self.discovery = crate::models::Discovery::start().ok();
        self.ui.refreshing = self.discovery.is_some();
        self.ui.picker.failed = self.discovery.is_none();
        if self.ui.picker.failed {
            crate::log::line("models: discovery failed to start");
        }
        self.dirty = true;
    }
    pub fn check_models(&mut self) {
        if let Some(model_job) = &mut self.discovery {
            match model_job.check() {
                Ok(None) => return,
                Ok(Some(groups)) => {
                    self.ui.picker.groups = groups;
                    self.ui.picker.failed = false;
                    self.ui.picker.align();
                }
                Err(_) => {
                    crate::log::line("models: discovery failed");
                    self.ui.picker.failed = true;
                }
            }
            self.discovery = None;
            self.ui.refreshing = false;
            self.dirty = true
        }
    }
    pub fn choose(&mut self, i: usize) {
        if self.ui.picker.commit(i) {
            self.stop_job_async(); // next launch resumes Dropy's conversation ID
            self.warmed = false;
        }
        self.dirty = true;
    }
}
