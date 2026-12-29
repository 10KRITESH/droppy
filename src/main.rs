mod agy;
mod app;
mod backend;
mod capture;
mod clipboard;
mod config;
mod context;
mod devtools;
mod focus;
mod font;
mod format;
mod ipc;
mod keys;
mod log;
mod models;
mod render;
mod ui;
mod wayland;
mod worker;
use anyhow::Result;
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().collect();
    let command = args
        .get(1)
        .map(|s| {
            s.to_str()
                .ok_or_else(|| anyhow::anyhow!("Invalid command encoding"))
        })
        .transpose()?;
    match command {
        None | Some("--toggle") => wayland::run(ipc::Command::Toggle),
        Some("--with-screen") => wayland::run(ipc::Command::ToggleWithScreen),
        Some("--region") => wayland::run(ipc::Command::ToggleRegion),
        Some("--settings") => {
            use std::os::unix::process::CommandExt;
            let exe = std::env::current_exe()?.with_file_name("droppy-settings");
            Err(std::process::Command::new(exe).exec().into())
        }
        Some("--reload") => wayland::run(ipc::Command::Reload),
        Some("--revoke-grants") => wayland::run(ipc::Command::RevokeGrants),
        Some("--cancel-task") => wayland::run(ipc::Command::CancelTask),
        Some("--settings-preview") => {
            use std::io::Read;
            let (appearance, expanded): (Option<config::Appearance>, bool) =
                serde_json::from_reader(std::io::stdin().take(4096))?;
            let mut style = ui::Style::load();
            if let Some(a) = appearance {
                anyhow::ensure!(a.valid(), "Invalid appearance");
                style = style.with_appearance(&a);
            }
            let (width, height, rgba) = devtools::settings_preview(style, expanded)?;
            let mut encoder = png::Encoder::new(std::io::stdout().lock(), width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.write_header()?.write_image_data(&rgba)?;
            Ok(())
        }
        Some("--ollama-models") => {
            let raw = read_stdin_bounded(1024)?;
            let endpoint: Option<String> = {
                let s = String::from_utf8_lossy(&raw);
                let trimmed = s.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    match serde_json::from_str::<Option<String>>(trimmed) {
                        Ok(ep) => ep,
                        Err(_) => {
                            print_json(&serde_json::json!({
                                "ok": false,
                                "models": [],
                                "message": "Invalid endpoint JSON"
                            }))?;
                            return Ok(());
                        }
                    }
                }
            };
            match backend::http::list_ollama_models(endpoint.as_deref()) {
                Ok(models) => print_json(&serde_json::json!({
                    "ok": true,
                    "models": models
                })),
                Err(e) => print_json(&serde_json::json!({
                    "ok": false,
                    "models": [],
                    "message": format!("{e:#}")
                })),
            }
        }
        Some("--test-provider") => {
            let raw = read_stdin_bounded(4096)?;
            let provider: config::ProviderConfig = match serde_json::from_slice(&raw) {
                Ok(p) => p,
                Err(_) => {
                    return print_json(&serde_json::json!({
                        "ok": false,
                        "message": "Invalid provider configuration JSON"
                    }));
                }
            };
            match backend::http::test_connection(&provider) {
                Ok(message) => print_json(&serde_json::json!({
                    "ok": true,
                    "message": message
                })),
                Err(e) => print_json(&serde_json::json!({
                    "ok": false,
                    "message": format!("{e:#}")
                })),
            }
        }
        Some("--key-status") => {
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct KeyReq {
                key_name: String,
            }
            let raw = read_stdin_bounded(1024)?;
            let req: KeyReq = serde_json::from_slice(&raw)?;
            config::validate_key_name(&req.key_name).map_err(|e| anyhow::anyhow!(e))?;
            let status = keys::status(&req.key_name);
            print_json(&serde_json::json!({
                "configured": status.is_configured(),
                "status": status.as_str()
            }))
        }
        Some("--key-store") => {
            use zeroize::Zeroize;
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct KeyStoreReq {
                key_name: String,
                secret: String,
            }
            impl Drop for KeyStoreReq {
                fn drop(&mut self) {
                    self.secret.zeroize();
                }
            }
            let raw = match read_stdin_bounded_zeroized(8192) {
                Ok(buf) => buf,
                Err(_) => {
                    return print_json(&serde_json::json!({
                        "ok": false,
                        "message": "Request too large or unreadable"
                    }));
                }
            };
            let req: KeyStoreReq = match serde_json::from_slice(&raw) {
                Ok(r) => r,
                Err(_) => {
                    return print_json(&serde_json::json!({
                        "ok": false,
                        "message": "Invalid key store payload"
                    }));
                }
            };
            match keys::store(&req.key_name, &req.secret) {
                Ok(()) => print_json(&serde_json::json!({
                    "ok": true,
                    "message": "Key saved to OS keyring"
                })),
                Err(e) => print_json(&serde_json::json!({
                    "ok": false,
                    "message": format!("{e:#}")
                })),
            }
        }
        Some("--key-clear") => {
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct KeyReq {
                key_name: String,
            }
            let raw = match read_stdin_bounded(1024) {
                Ok(buf) => buf,
                Err(_) => {
                    return print_json(&serde_json::json!({
                        "ok": false,
                        "message": "Request too large or unreadable"
                    }));
                }
            };
            let req: KeyReq = match serde_json::from_slice(&raw) {
                Ok(r) => r,
                Err(_) => {
                    return print_json(&serde_json::json!({
                        "ok": false,
                        "message": "Invalid key clear payload"
                    }));
                }
            };
            match keys::clear(&req.key_name) {
                Ok(()) => print_json(&serde_json::json!({
                    "ok": true,
                    "message": "Key removed from OS keyring"
                })),
                Err(e) => print_json(&serde_json::json!({
                    "ok": false,
                    "message": format!("{e:#}")
                })),
            }
        }
        Some("--quit") => wayland::run(ipc::Command::Quit),
        Some("--status") => wayland::run(ipc::Command::Status),
        Some("--preview") => devtools::preview(args.get(2).map(std::path::Path::new)),
        Some("--bench") => devtools::benchmark(),
        _ => anyhow::bail!(
            "Usage: droppy [--toggle | --with-screen | --region | --status | --settings | --reload | --revoke-grants | --cancel-task | --ollama-models | --test-provider | --key-status | --key-store | --key-clear | --quit | --preview frames-directory | --bench]"
        ),
    }
}

fn read_stdin_bounded(limit: usize) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut buf = Vec::new();
    std::io::stdin()
        .take((limit + 1) as u64)
        .read_to_end(&mut buf)?;
    anyhow::ensure!(buf.len() <= limit, "Input exceeds {limit} bytes");
    Ok(buf)
}

fn read_stdin_bounded_zeroized(limit: usize) -> Result<zeroize::Zeroizing<Vec<u8>>> {
    use std::io::Read;
    let mut buf = zeroize::Zeroizing::new(Vec::new());
    let mut chunk = zeroize::Zeroizing::new([0u8; 1024]);
    let stdin = std::io::stdin();
    let mut handle = stdin.lock();
    loop {
        let n = handle.read(chunk.as_mut_slice())?;
        if n == 0 {
            break;
        }
        let needed = buf.len().saturating_add(n);
        anyhow::ensure!(
            agy::grow_zeroized(&mut buf, needed, limit),
            "Input exceeds {limit} bytes"
        );
        buf.extend_from_slice(&chunk[..n]);
    }
    Ok(buf)
}

fn print_json(value: &serde_json::Value) -> Result<()> {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    serde_json::to_writer(&mut out, value)?;
    out.write_all(b"\n")?;
    out.flush()?;
    Ok(())
}
