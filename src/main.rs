// no windows_subsystem attribute: it's a CLI first (GitHub Action), GUI second

mod api;
mod cli;
mod rotate;
mod rules;
#[cfg(feature = "gui")]
mod app;
#[cfg(feature = "gui")]
mod config;
#[cfg(feature = "gui")]
mod theme;
#[cfg(feature = "gui")]
mod ui;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(code) = cli::run(&args) {
        std::process::exit(code);
    }
    #[cfg(feature = "gui")]
    {
        let opts = eframe::NativeOptions {
            viewport: eframe::egui::ViewportBuilder::default()
                .with_title("Rotation Bot")
                .with_app_id("rotation-bot")
                .with_inner_size([1240.0, 780.0])
                .with_min_inner_size([900.0, 540.0]),
            ..Default::default()
        };
        if let Err(e) = eframe::run_native("Rotation Bot", opts, Box::new(|cc| Ok(Box::new(app::App::new(cc))))) {
            eprintln!("rotation-bot: {e}");
            std::process::exit(1);
        }
    }
    #[cfg(not(feature = "gui"))]
    {
        eprintln!("built without the gui, see rotation-bot --help");
        std::process::exit(2);
    }
}
