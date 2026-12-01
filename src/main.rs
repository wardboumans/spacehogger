#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod drives;
mod scan;
mod theme;
mod tree;
mod treemap;
mod util;

use std::path::PathBuf;

use eframe::egui;

fn main() -> eframe::Result {
    // Deep folder trees recurse on rayon workers; give them room.
    let _ = rayon::ThreadPoolBuilder::new().stack_size(16 << 20).build_global();

    let mut args = std::env::args().skip(1);
    let first = args.next();

    // `space-hogger --bench <path>`: scan without UI and print timings.
    if first.as_deref() == Some("--bench") {
        let path = scan::normalize(PathBuf::from(args.next().unwrap_or_else(|| "C:\\".into())));
        let progress = scan::Progress::default();
        let start = std::time::Instant::now();
        let tree = scan::scan(&path, &progress).expect("scan cancelled");
        let root = tree.node(tree.root);
        println!(
            "{}: {} in {} files, {} folders, {} unreadable — {:.2}s",
            path.display(),
            util::bytes(root.size),
            util::count(root.files),
            util::count(root.dirs),
            util::count(tree.errors),
            start.elapsed().as_secs_f64()
        );
        for &id in tree.largest_files(tree.root, 5).iter() {
            println!("  {:>10}  {}", util::bytes(tree.node(id).size), tree.path(id).display());
        }
        return Ok(());
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Space Hogger")
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([760.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Space Hogger",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, first.map(PathBuf::from))))),
    )
}
