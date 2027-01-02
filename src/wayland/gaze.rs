//! Hyprland can provide desktop coordinates outside the layer's input region.
//! These samples are for the mascot only, never for hit testing or focus.
use std::{
    io::{Read, Write},
    os::unix::net::{UnixDatagram, UnixStream},
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant},
};

pub(super) struct Tracker {
    pub socket: UnixDatagram,
    cmd: mpsc::Sender<()>,
}

fn query(path: &Path, command: &[u8]) -> Option<serde_json::Value> {
    let mut stream = UnixStream::connect(path).ok()?;
    let limit = Some(Duration::from_millis(100));
    stream.set_read_timeout(limit).ok()?;
    stream.set_write_timeout(limit).ok()?;
    stream.write_all(command).ok()?;
    let mut data = Vec::new();
    stream.take(512 * 1024).read_to_end(&mut data).ok()?;
    serde_json::from_slice(&data).ok()
}

fn xy(v: &serde_json::Value) -> Option<(f32, f32)> {
    Some((v.get("x")?.as_f64()? as f32, v.get("y")?.as_f64()? as f32))
}

fn origin(layers: &serde_json::Value, pid: u32) -> Option<(f32, f32)> {
    layers
        .as_object()?
        .values()
        .filter_map(|output| output.get("levels")?.as_object())
        .flat_map(|levels| levels.values())
        .filter_map(|level| level.as_array())
        .flatten()
        .find(|layer| layer["namespace"] == "droppy" && layer["pid"] == pid)
        .and_then(xy)
}

impl Tracker {
    pub fn start() -> Option<Self> {
        let path = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?)
            .join("hypr")
            .join(std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?)
            .join(".socket.sock");
        Self::start_at(path)
    }

    fn start_at(path: PathBuf) -> Option<Self> {
        let (socket, tx) = UnixDatagram::pair().ok()?;
        socket.set_nonblocking(true).ok()?;
        tx.set_nonblocking(true).ok()?;
        let (cmd, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("pip-gaze".into())
            .spawn(move || {
                let mut base = None;
                let mut refresh = Instant::now();
                let mut prev = None;
                let mut moved = Instant::now();
                loop {
                    let now = Instant::now();
                    if now >= refresh {
                        base =
                            query(&path, b"j/layers").and_then(|v| origin(&v, std::process::id()));
                        refresh = now
                            + if base.is_some() {
                                Duration::from_secs(2)
                            } else {
                                Duration::from_millis(250)
                            };
                    }
                    let point = base.and_then(|(x, y)| {
                        let (px, py) = xy(&query(&path, b"j/cursorpos")?)?;
                        Some((px - x, py - y))
                    });
                    if point != prev {
                        let (x, y) = point.unwrap_or((f32::NAN, f32::NAN));
                        let mut buf = [0; 8];
                        buf[..4].copy_from_slice(&x.to_ne_bytes());
                        buf[4..].copy_from_slice(&y.to_ne_bytes());
                        if tx.send(&buf).is_ok() {
                            prev = point;
                            moved = now;
                        }
                    }
                    let delay = if moved.elapsed() < Duration::from_millis(350) {
                        32
                    } else {
                        100
                    };
                    match rx.recv_timeout(Duration::from_millis(delay)) {
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Ok(()) => {
                            while rx.try_recv().is_ok() {}
                            base = None;
                            prev = None;
                            refresh = Instant::now();
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .ok()?;
        Some(Self { socket, cmd })
    }

    pub fn reset(&self) {
        let mut bytes = [0; 8];
        while self.socket.recv(&mut bytes).is_ok() {}
        let _ = self.cmd.send(());
    }

    pub fn drain(&self, target: &mut Option<(f32, f32)>) -> bool {
        let old = *target;
        let mut bytes = [0; 8];
        while let Ok(8) = self.socket.recv(&mut bytes) {
            let x = f32::from_ne_bytes(bytes[..4].try_into().unwrap());
            let y = f32::from_ne_bytes(bytes[4..].try_into().unwrap());
            *target = x.is_finite().then_some((x, y));
        }
        *target != old
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        os::unix::net::UnixListener,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, Instant},
    };

    #[test]
    fn matches_own_surface_on_negative_output() {
        let layers = serde_json::json!({"external":{"levels":{"3":[
            {"namespace":"droppy","pid":41,"x":100,"y":0},
            {"namespace":"droppy","pid":42,"x":-1350,"y":50}
        ]}}});
        assert_eq!(super::origin(&layers, 42), Some((-1350., 50.)));
        assert_eq!(super::origin(&layers, 43), None);
    }

    #[test]
    fn reset_invalidates_cached_origin_immediately() {
        let dir = std::env::temp_dir().join(format!("droppy-gaze-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sock_path = dir.join(".socket.sock");
        let listener = UnixListener::bind(&sock_path).unwrap();
        listener.set_nonblocking(true).unwrap();

        let moved = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let moved_srv = moved.clone();
        let stop_srv = stop.clone();
        let pid = std::process::id();
        let server = std::thread::spawn(move || {
            while !stop_srv.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(50)));
                        let mut buf = [0u8; 32];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        let reply = if &buf[..n] == b"j/layers" {
                            let (x, y) = if moved_srv.load(Ordering::Relaxed) {
                                (300, 200)
                            } else {
                                (100, 50)
                            };
                            serde_json::json!({"main":{"levels":{"3":[
                                {"namespace":"droppy","pid":pid,"x":x,"y":y}
                            ]}}})
                        } else {
                            serde_json::json!({"x":400,"y":300})
                        };
                        let _ = stream.write_all(reply.to_string().as_bytes());
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let tracker = super::Tracker::start_at(sock_path.clone()).unwrap();
        let mut gaze = None;
        let deadline = Instant::now() + Duration::from_millis(500);
        while Instant::now() < deadline && gaze != Some((300., 250.)) {
            tracker.drain(&mut gaze);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(gaze, Some((300., 250.)));

        moved.store(true, Ordering::Relaxed);
        gaze = None;
        tracker.reset();

        // Must pick up the new origin well before the 2-second periodic refresh.
        let deadline = Instant::now() + Duration::from_millis(500);
        while Instant::now() < deadline && gaze != Some((100., 100.)) {
            tracker.drain(&mut gaze);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(gaze, Some((100., 100.)));

        drop(tracker);
        stop.store(true, Ordering::Relaxed);
        let _ = server.join();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
