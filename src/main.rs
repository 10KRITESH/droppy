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
        Some("--quit") => wayland::run(ipc::Command::Quit),
        Some("--status") => wayland::run(ipc::Command::Status),
        Some("--preview") => devtools::preview(args.get(2).map(std::path::Path::new)),
        Some("--bench") => devtools::benchmark(),
        _ => anyhow::bail!(
            "Usage: dropy [--toggle | --with-screen | --region | --status | --quit | --preview [frames-directory] | --bench]"
        ),
    }
}
