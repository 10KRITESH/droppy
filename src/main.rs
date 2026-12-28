mod agy;
mod app;
mod capture;
mod clipboard;
mod config;
mod context;
mod devtools;
mod focus;
mod font;
mod format;
mod ipc;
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
            let exe = std::env::current_exe()?.with_file_name("dropy-settings");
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
        Some("--quit") => wayland::run(ipc::Command::Quit),
        Some("--status") => wayland::run(ipc::Command::Status),
        Some("--preview") => devtools::preview(args.get(2).map(std::path::Path::new)),
        Some("--bench") => devtools::benchmark(),
        _ => anyhow::bail!(
            "Usage: dropy [--toggle | --with-screen | --region | --status | --settings | --reload | --revoke-grants | --cancel-task | --quit | --preview frames-directory | --bench]"
        ),
    }
}
