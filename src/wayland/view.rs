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
}
fn layer_anchor(anchor: crate::config::Anchor) -> layer::Anchor {
    match anchor {
        crate::config::Anchor::Top => layer::Anchor::Top,
        crate::config::Anchor::Center => layer::Anchor::empty(),
        crate::config::Anchor::Bottom => layer::Anchor::Bottom,
    }
}

fn placement_margins(margin: i32, anchor: crate::config::Anchor) -> (i32, i32) {
    match anchor {
        crate::config::Anchor::Top => (margin, 0),
        crate::config::Anchor::Center => (0, 0),
        crate::config::Anchor::Bottom => (0, margin),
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
        panel.set_anchor(layer_anchor(anchor));
        panel.set_exclusive_zone(-1);
        panel.set_keyboard_interactivity(layer::KeyboardInteractivity::Exclusive);
        panel.set_size(WIDTH, HEIGHT);
        panel.set_margin(top, 0, bottom, 0);
        surface.commit();
        Ok(Self {
            surface,
            panel,
            buffers,
            pixels,
        })
    }
    pub fn set_placement(&self, margin_top: i32, anchor: crate::config::Anchor) {
        let (top, bottom) = placement_margins(margin_top, anchor);
        self.panel.set_anchor(layer_anchor(anchor));
        self.panel.set_margin(top, 0, bottom, 0);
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
        _: wl_buffer::Event,
        busy: &Arc<AtomicBool>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        busy.store(false, Ordering::Relaxed);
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
