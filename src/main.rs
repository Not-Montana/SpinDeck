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

use gtk4::prelude::*;
use gtk4::Application;

use std::path::PathBuf;

fn main() {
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
