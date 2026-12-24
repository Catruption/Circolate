mod app;
mod audio;
mod model;

use eframe::egui;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1360.0, 820.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Circolate Shape Editor",
        options,
        Box::new(|_cc| Box::new(app::App::new())),
    )
}
