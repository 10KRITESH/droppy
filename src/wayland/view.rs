use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};

// Each mapped surface owns distinct backing storage. The compositor may keep
// the old memfd alive even after the client destroys its wl_buffer objects.
pub(super) struct View {
    pub surface: wl_surface::WlSurface,
    panel: layer::ZwlrLayerSurfaceV1,
    pub buffers: [(wl_buffer::WlBuffer, Arc<AtomicBool>); 2],
    pub pixels: memmap2::MmapMut,
    pub changes: BufferChanges,
}
/// Track the difference between the two buffers, including when the same
/// buffer is released and reused for several consecutive commits.
#[derive(Default)]
pub(super) struct BufferChanges {
    front: Option<usize>,
    offset: u32,
    stale: Option<crate::render::Damage>,
}

impl BufferChanges {
    pub fn update(
        &mut self,
        pixels: &mut [u8],
        index: usize,
        canvas: &[u8],
        mut dirty: crate::render::Damage,
        offset: u32,
    ) -> crate::render::Damage {
        use crate::render::{Damage, bgra_rect};
        let (first, second) = pixels.split_at_mut(BYTES);
        let (dst, other) = if index == 0 {
            (first, second)
        } else {
            (second, first)
        };
        let previous = self.front.replace(index);
        let start = (offset * WIDTH * 4) as usize;
        if self.offset != offset {
            self.offset = offset;
            dst[..start].fill(0);
            bgra_rect(
                canvas,
                &mut dst[start..],
                Damage {
                    h: HEIGHT - offset,
                    ..Damage::FULL
                },
            );
            self.stale = Some(Damage::FULL);
            return Damage::FULL;
        }
        if previous != Some(index)
            && let Some(rect) = self.stale.take()
        {
            // The other buffer may still be in use by the compositor. Only read it.
            for y in rect.y..rect.y + rect.h {
                let start = (y * WIDTH + rect.x) as usize * 4;
                let range = start..start + rect.w as usize * 4;
                dst[range.clone()].copy_from_slice(&other[range]);
            }
        }
        dirty.h = dirty.h.min((HEIGHT - offset).saturating_sub(dirty.y));
        let mut changed = bgra_rect(canvas, &mut dst[start..], dirty);
        if !changed.is_empty() {
            changed.y += offset;
        }
        self.stale = Some(self.stale.unwrap_or(Damage::EMPTY).union(changed));
        if previous.is_none() {
            Damage::FULL
        } else {
            changed
        }
    }
}

// Layout coordinates start at TOP. Translate inside the fixed-size surface
// so compact and expanded panels have identical margins on the anchored edge.
pub(super) fn panel_offset(anchor: crate::config::Anchor, height: f32) -> u32 {
    let extra = HEIGHT.saturating_sub(height.round() as u32 + 2 * TOP as u32);
    match anchor {
        crate::config::Anchor::Top => 0,
        crate::config::Anchor::Center => extra / 2,
        crate::config::Anchor::Bottom => extra,
    }
}

fn layer_anchor(anchor: crate::config::Anchor) -> layer::Anchor {
    match anchor {
        crate::config::Anchor::Top => layer::Anchor::Top,
        crate::config::Anchor::Center => layer::Anchor::empty(),
        crate::config::Anchor::Bottom => layer::Anchor::Bottom,
    }
}

fn horizontal_layer_anchor(anchor: crate::config::HorizontalAnchor) -> layer::Anchor {
    match anchor {
        crate::config::HorizontalAnchor::Left => layer::Anchor::Left,
        crate::config::HorizontalAnchor::Center => layer::Anchor::empty(),
        crate::config::HorizontalAnchor::Right => layer::Anchor::Right,
    }
}

fn placement_margins(margin: i32, anchor: crate::config::Anchor) -> (i32, i32) {
    match anchor {
        crate::config::Anchor::Top => (margin, 0),
        crate::config::Anchor::Center => (0, 0),
        crate::config::Anchor::Bottom => (0, margin),
    }
}

fn horizontal_margins(margin: i32, anchor: crate::config::HorizontalAnchor) -> (i32, i32) {
    match anchor {
        crate::config::HorizontalAnchor::Left => (margin, 0),
        crate::config::HorizontalAnchor::Center => (0, 0),
        crate::config::HorizontalAnchor::Right => (0, margin),
    }
}

impl View {
    pub fn new(
        shm: &wl_shm::WlShm,
        comp: &wl_compositor::WlCompositor,
        manager: &shell::ZwlrLayerShellV1,
        q: &QueueHandle<State>,
        margin_top: i32,
        anchor: crate::config::Anchor,
        horizontal_anchor: crate::config::HorizontalAnchor,
    ) -> Result<Self> {
        let fd = memfd_create(
            "droppy-pixels",
            MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
        )?;
        ftruncate(&fd, (2 * BYTES) as u64)?;
        fcntl_add_seals(&fd, SealFlags::SHRINK | SealFlags::GROW)?;
        // SAFETY: private, sealed, fixed-size memfd, only written here and only after the
        // compositor releases the corresponding buffer. Cannot be resized during use.
        let pixels = unsafe { memmap2::MmapMut::map_mut(&fd)? };
        let pool = shm.create_pool(fd.as_fd(), (2 * BYTES) as i32, q, ());
        let buffers = std::array::from_fn(|i| {
            let busy = Arc::new(AtomicBool::new(false));
            (
                pool.create_buffer(
                    (i * BYTES) as i32,
                    WIDTH as i32,
                    HEIGHT as i32,
                    (WIDTH * 4) as i32,
                    wl_shm::Format::Argb8888,
                    q,
                    busy.clone(),
                ),
                busy,
            )
        });
        pool.destroy();
        let surface = comp.create_surface(q, ());
        let panel = manager.get_layer_surface(
            &surface,
            None,
            shell::Layer::Overlay,
            "droppy".into(),
            q,
            (),
        );
        let (top, bottom) = placement_margins(margin_top, anchor);
        let (left, right) = horizontal_margins(margin_top, horizontal_anchor);
        panel.set_anchor(layer_anchor(anchor) | horizontal_layer_anchor(horizontal_anchor));
        panel.set_exclusive_zone(-1);
        panel.set_keyboard_interactivity(layer::KeyboardInteractivity::Exclusive);
        panel.set_size(WIDTH, HEIGHT);
        panel.set_margin(top, right, bottom, left);
        surface.commit();
        Ok(Self {
            surface,
            panel,
            buffers,
            pixels,
            changes: BufferChanges::default(),
        })
    }
    pub fn set_placement(
        &self,
        margin_top: i32,
        anchor: crate::config::Anchor,
        horizontal_anchor: crate::config::HorizontalAnchor,
    ) {
        let (top, bottom) = placement_margins(margin_top, anchor);
        let (left, right) = horizontal_margins(margin_top, horizontal_anchor);
        self.panel
            .set_anchor(layer_anchor(anchor) | horizontal_layer_anchor(horizontal_anchor));
        self.panel.set_margin(top, right, bottom, left);
        self.surface.commit();
    }
}
impl Drop for View {
    fn drop(&mut self) {
        for (buf, _) in &self.buffers {
            buf.destroy();
        }
        self.panel.destroy();
        self.surface.destroy();
    }
}
impl Dispatch<wl_buffer::WlBuffer, Arc<AtomicBool>> for State {
    fn event(
        _: &mut Self,
        _: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        busy: &Arc<AtomicBool>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            busy.store(false, Ordering::Relaxed);
        }
    }
}
impl Dispatch<wl_callback::WlCallback, mpsc::Sender<()>> for State {
    fn event(
        _: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        sent: &mpsc::Sender<()>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let _ = sent.send(());
    }
}

pub(super) fn wait_hidden(
    hidden: mpsc::Receiver<()>,
    cancel: &AtomicBool,
    timeout: Duration,
) -> bool {
    let deadline = Instant::now() + timeout;
    while !cancel.load(Ordering::Relaxed) && Instant::now() < deadline {
        let wait = deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(20));
        match hidden.recv_timeout(wait) {
            Ok(()) => return !cancel.load(Ordering::Relaxed),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    false
}

#[test]
fn hide_barrier_requires_acknowledgment() {
    let cancel = AtomicBool::new(false);
    let (tx, rx) = mpsc::channel();
    assert!(!wait_hidden(rx, &cancel, Duration::from_millis(5)));
    drop(tx);
    let (tx, rx) = mpsc::channel();
    tx.send(()).unwrap();
    assert!(wait_hidden(rx, &cancel, Duration::from_secs(1)));
    let (tx, rx) = mpsc::channel();
    tx.send(()).unwrap();
    cancel.store(true, Ordering::Relaxed);
    assert!(!wait_hidden(rx, &cancel, Duration::from_secs(1)));
}
