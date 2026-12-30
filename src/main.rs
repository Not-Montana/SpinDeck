mod config;
mod disc;
mod gamepad;
mod icon;
mod library;
mod mpv;
mod thumbnails;
mod ui;
mod updater;
mod visualizer;
#[cfg(windows)]
mod win_video;

use gtk4::prelude::*;
use gtk4::Application;

use std::path::PathBuf;

fn configure_platform_graphics() {
    #[cfg(windows)]
    {
        // GTK 4.18+/4.24+ on Windows gates DirectComposition behind GDK_DEBUG=dcomp.
        // Without it, BOTH GskVulkanRenderer and GskGLRenderer fail to realize
        // ("requires Direct Composition") and silently fall back to CPU GskCairoRenderer,
        // causing severe UI & video stutter even when GSK_RENDERER=vulkan is set.
        let cur_debug = std::env::var("GDK_DEBUG").unwrap_or_default();
        let has_dcomp = cur_debug
            .split(|c| c == ':' || c == ',' || c == ' ')
            .any(|tok| tok.eq_ignore_ascii_case("dcomp"));
        if !has_dcomp {
            let next_debug = if cur_debug.trim().is_empty() {
                "dcomp".to_string()
            } else {
                format!("{cur_debug}:dcomp")
            };
            std::env::set_var("GDK_DEBUG", next_debug);
        }

        // Prefer native Vulkan on Windows (especially Qualcomm Adreno on Windows ARM64,
        // where OpenGL goes through Mesa OpenGL-on-D3D12). GTK4 automatically falls
        // back to GL -> Cairo if Vulkan is unavailable on a given machine.
        if std::env::var_os("GSK_RENDERER").is_none() {
            std::env::set_var("GSK_RENDERER", "vulkan");
        }
    }

    #[cfg(target_os = "linux")]
    {
        // On Linux, libmpv renders into an OpenGL GtkGLArea. If GTK4 defaults to
        // its Vulkan renderer (GTK 4.14+), every video frame incurs an OpenGL ->
        // Vulkan cross-API synchronization/copy, causing microstutters. Default
        // to `ngl` so the UI and GtkGLArea share the same OpenGL/EGL context.
        if std::env::var_os("GSK_RENDERER").is_none() {
            std::env::set_var("GSK_RENDERER", "ngl");
        }
    }
}

fn main() {
    configure_platform_graphics();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let (initial_path, snapshot) = if args.len() >= 3 && args[0] == "--snapshot" {
        (
            None,
            Some(ui::SnapshotRequest {
                page: args[1].clone(),
                out_path: PathBuf::from(&args[2]),
            }),
        )
    } else {
        (args.first().map(PathBuf::from), None)
    };

    let app = Application::builder()
        .application_id("dev.spindeck.Player")
        .build();

    app.connect_activate(move |app| {
        if snapshot.is_none() {
            icon::sync_icon_for_os_theme();
        }
        ui::build_app(app, initial_path.clone(), snapshot.clone());
    });

    app.run_with_args::<&str>(&[]);
}
