//! The first run: find the player's ROM, check it in plain words, and show
//! a building screen while the game is compiled from it.

use n64rom::{Rom, RomError};
use std::path::{Path, PathBuf};

/// The player's ROM, checked: the right game, region and dump. A `.v64`
/// or `.n64` copy of it is fine.
pub fn check_rom(path: &Path) -> Result<Rom, String> {
    check_rom_with(path, Rom::is_known_good)
}

/// `check_rom` with another test for the known good dump.
pub fn check_rom_with(path: &Path, known_good: impl Fn(&Rom) -> bool) -> Result<Rom, String> {
    let rom = match Rom::open(path) {
        Ok(r) => r,
        Err(RomError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("That file is not there any more: {}", path.display()))
        }
        Err(RomError::Io(e)) => return Err(format!("That file could not be read ({e}): {}", path.display())),
        Err(_) => return Err(format!("That file is not an N64 ROM: {}", path.display())),
    };
    let h = rom.header();
    if &h.code[..3] != b"NC2" {
        let name = if h.name.trim().is_empty() { "another game".to_string() } else { h.name.trim().to_string() };
        return Err(format!("This is {name}, not Clay Fighter: Sculptor's Cut"));
    }
    if h.code[3] != b'E' {
        return Err(format!("This is the {} version; you need the USA one (NC2E)", region(h.code[3])));
    }
    if !known_good(&rom) {
        return Err("This copy of the ROM is damaged or modified".into());
    }
    Ok(rom)
}

fn region(c: u8) -> String {
    match c {
        b'P' | b'X' | b'Y' => "European".into(),
        b'J' => "Japanese".into(),
        b'D' => "German".into(),
        b'F' => "French".into(),
        b'I' => "Italian".into(),
        b'S' => "Spanish".into(),
        b'U' => "Australian".into(),
        other => format!("{} region", other as char),
    }
}

/// Opens the system file picker for a ROM.
pub fn pick_rom() -> Option<PathBuf> {
    rfd::FileDialog::new().set_title("Choose your Clay Fighter: Sculptor's Cut ROM").add_filter("N64 ROM", &["z64", "v64", "n64"]).pick_file()
}

/// The first-run screen: why a ROM is needed, and a button to choose one.
/// True when the player pressed it.
pub fn first_run_ui(ctx: &egui::Context, problem: Option<&str>) -> bool {
    let mut choose = false;
    egui::CentralPanel::default().show(ctx, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.25);
            ui.heading("Clay Fighter: Sculptor's Cut");
            ui.add_space(12.0);
            match problem {
                Some(p) => {
                    ui.label(p);
                    ui.add_space(6.0);
                    ui.label("Choose your own copy of the game: the USA cartridge, as a .z64, .v64 or .n64 file.");
                }
                None => {
                    ui.label("To play, choose your own copy of the game: the USA cartridge, as a .z64, .v64 or .n64 file.");
                }
            }
            ui.add_space(12.0);
            choose = ui.button("Choose ROM...").clicked();
            ui.add_space(6.0);
            ui.small("Your choice is remembered. Esc quits.");
        });
    });
    choose
}

/// The building screen while the game is compiled from the ROM.
pub fn building_ui(ctx: &egui::Context, done: usize, total: usize) {
    egui::CentralPanel::default().show(ctx, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.4);
            ui.heading("Building the game from your ROM...");
            ui.add_space(12.0);
            let f = if total == 0 { 1.0 } else { done as f32 / total as f32 };
            ui.add(egui::ProgressBar::new(f).desired_width(320.0));
        });
    });
}
