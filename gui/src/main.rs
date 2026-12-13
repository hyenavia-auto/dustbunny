//! Dustbunny GUI: five screens, no settings required to start.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;

use dustbunny_core as core;
use eframe::egui::{self, RichText};

#[cfg(windows)]
mod win {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLogicalDrives() -> u32;
        fn GetDriveTypeW(root: *const u16) -> u32;
        fn GetDiskFreeSpaceExW(dir: *const u16, free: *mut u64, total: *mut u64, total_free: *mut u64) -> i32;
    }

    const DRIVE_FIXED: u32 = 3;

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    pub fn fixed_drives() -> Vec<String> {
        let mask = unsafe { GetLogicalDrives() };
        (0..26u32)
            .filter(|i| mask & (1 << i) != 0)
            .map(|i| format!("{}:\\", (b'A' + i as u8) as char))
            .filter(|root| unsafe { GetDriveTypeW(wide(root).as_ptr()) } == DRIVE_FIXED)
            .collect()
    }

    pub fn free_total(root: &str) -> Option<(u64, u64)> {
        let w = wide(root);
        let (mut free, mut total, mut total_free) = (0u64, 0u64, 0u64);
        let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut free, &mut total, &mut total_free) };
        (ok != 0).then_some((free, total))
    }
}

fn fmt_bytes(b: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < 4 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{b} B") } else { format!("{v:.1} {}", U[i]) }
}

fn human_ago(secs: u64) -> String {
    let d = core::now().saturating_sub(secs);
    let n = |v: u64, unit: &str| {
        if v == 1 { format!("1 {unit} ago") } else { format!("{v} {unit}s ago") }
    };
    match d {
        0..=90 => "just now".into(),
        91..=3599 => n(d / 60, "minute"),
        3600..=86_399 => n(d / 3600, "hour"),
        _ => n(d / 86_400, "day"),
    }
}

enum Screen {
    Home,
    Scanning,
    Result,
    Confirm,
    Done,
}

enum Msg {
    Done(Box<core::Report>),
}

struct App {
    screen: Screen,
    report: Option<core::Report>,
    rx: Option<Receiver<Msg>>,
    progress: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    started: Instant,
    details: bool,
    whole_pc: bool,
    freed: u64,
    failed: usize,
    note: String,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.all_styles_mut(|style| {
            style.text_styles = [
                (egui::TextStyle::Heading, egui::FontId::proportional(30.0)),
                (egui::TextStyle::Body, egui::FontId::proportional(17.0)),
                (egui::TextStyle::Button, egui::FontId::proportional(19.0)),
                (egui::TextStyle::Small, egui::FontId::proportional(13.0)),
            ]
            .into();
            style.spacing.item_spacing = egui::vec2(8.0, 10.0);
            style.spacing.button_padding = egui::vec2(18.0, 12.0);
        });

        Self {
            screen: Screen::Home,
            report: None,
            rx: None,
            progress: Arc::new(AtomicU64::new(0)),
            cancel: Arc::new(AtomicBool::new(false)),
            started: Instant::now(),
            details: false,
            whole_pc: false,
            freed: 0,
            failed: 0,
            note: String::new(),
        }
    }

    fn start_scan(&mut self) {
        let rules = core::load_rules();
        let scope: Vec<PathBuf> = if self.whole_pc {
            #[cfg(windows)]
            {
                win::fixed_drives().into_iter().map(PathBuf::from).collect()
            }
            #[cfg(not(windows))]
            {
                vec![]
            }
        } else {
            vec![]
        };
        let (tx, rx) = channel();
        let progress = self.progress.clone();
        let cancel = self.cancel.clone();
        progress.store(0, Ordering::Relaxed);
        cancel.store(false, Ordering::Relaxed);
        self.rx = Some(rx);
        self.started = Instant::now();
        self.note.clear();
        self.screen = Screen::Scanning;
        std::thread::spawn(move || {
            let report = core::scan(&rules, &scope, &progress, &cancel);
            core::save_report(&report);
            let _ = tx.send(Msg::Done(Box::new(report)));
        });
    }

    fn clean_now(&mut self) {
        let Some(report) = &self.report else { return };
        let items = report.checked_items();
        let log = core::clean(&items, false);
        self.freed = log.bytes;
        self.failed = log.failed.len();
        self.screen = Screen::Done;
    }

    fn poll(&mut self) {
        let mut done = None;
        if let Some(rx) = &self.rx {
            for msg in rx.try_iter() {
                match msg {
                    Msg::Done(r) => done = Some(r),
                }
            }
        }
        if let Some(r) = done {
            self.rx = None;
            self.report = Some(*r);
            self.screen = Screen::Result;
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll();
        if matches!(self.screen, Screen::Home) && self.report.is_none() {
            self.report = core::load_report();
        }

        let frame = egui::Frame::central_panel(ui.style()).inner_margin(28.0);
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            ui.heading("Dustbunny");
            ui.label(RichText::new("Finds files your PC does not need.").weak());
            ui.add_space(12.0);
            match self.screen {
                Screen::Home => self.home(ui),
                Screen::Scanning => self.scanning(ui),
                Screen::Result => self.result(ui),
                Screen::Confirm => self.confirm(ui),
                Screen::Done => self.done(ui),
            }
            if !self.note.is_empty() {
                ui.add_space(10.0);
                ui.label(RichText::new(&self.note).small().weak());
            }
        });
    }
}

impl App {
    fn home(&mut self, ui: &mut egui::Ui) {
        #[cfg(windows)]
        let (free, total) = win::free_total("C:\\").unwrap_or((0, 0));
        #[cfg(not(windows))]
        let (free, total) = (0u64, 0u64);

        if total > 0 {
            ui.label(format!("Free space: {} of {}", fmt_bytes(free), fmt_bytes(total)));
        }
        match &self.report {
            Some(r) => ui.label(RichText::new(format!("Last checked: {}", human_ago(r.scanned_at))).weak()),
            None => ui.label(RichText::new("Not checked yet.").weak()),
        };
        ui.add_space(18.0);
        let check = egui::Button::new(RichText::new("Check this PC").size(22.0)).min_size(egui::vec2(260.0, 0.0));
        if ui.add(check).clicked() {
            self.start_scan();
        }
        ui.add_space(8.0);
        if self.report.is_some() && ui.button("Show last result").clicked() {
            self.screen = Screen::Result;
        }
        ui.add_space(14.0);
        ui.checkbox(&mut self.whole_pc, "Include all drives when looking for developer caches");
        ui.label(RichText::new("Takes longer. Windows system files are never touched.").small().weak());
    }

    fn scanning(&mut self, ui: &mut egui::Ui) {
        let n = self.progress.load(Ordering::Relaxed);
        ui.add(egui::Spinner::new().size(28.0));
        ui.label(format!("Checked {n} files so far…"));
        ui.label(RichText::new("Safe to leave this window open.").small().weak());
        ui.add_space(12.0);
        if ui.button("Cancel").clicked() {
            self.cancel.store(true, Ordering::Relaxed);
            self.screen = Screen::Home;
            self.note = "Scan stopped. Nothing was deleted.".into();
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
    }

    fn result(&mut self, ui: &mut egui::Ui) {
        let (cleanable, skipped) = match self.report.as_ref() {
            Some(r) => (r.cleanable(), r.skipped),
            None => {
                ui.label("No result yet.");
                return;
            }
        };

        if cleanable == 0 {
            ui.label(RichText::new("Your PC is already clean.").size(24.0));
            ui.label("Nothing here is worth removing right now.");
            ui.add_space(12.0);
            if ui.button("Check again").clicked() {
                self.start_scan();
            }
            return;
        }

        ui.label(RichText::new("Can be cleaned").weak());
        ui.label(RichText::new(fmt_bytes(cleanable)).size(40.0).strong());
        ui.label(RichText::new(format!("That is about {} photos.", cleanable / 4_000_000)).weak());
        ui.add_space(16.0);
        let clean = egui::Button::new(RichText::new(format!("Clean {}", fmt_bytes(cleanable))).size(21.0))
            .min_size(egui::vec2(260.0, 0.0));
        if ui.add(clean).clicked() {
            self.screen = Screen::Confirm;
        }
        ui.add_space(8.0);
        if ui.button(if self.details { "Hide details" } else { "See details" }).clicked() {
            self.details = !self.details;
        }

        if self.details && let Some(rep) = self.report.as_mut() {
            ui.separator();
            egui::ScrollArea::vertical().max_height(190.0).show(ui, |ui| {
                for r in &mut rep.rules {
                    if r.tier == core::Tier::Caution {
                        ui.checkbox(&mut r.checked, format!("{} — {}", r.label, fmt_bytes(r.bytes)));
                        ui.label(RichText::new(&r.note).small().weak());
                    } else {
                        ui.label(format!("{} — {} ({} items)", r.label, fmt_bytes(r.bytes), r.items.len()));
                    }
                }
            });
        }

        if skipped > 0 {
            ui.add_space(6.0);
            ui.label(RichText::new(format!("{skipped} folders skipped (need administrator).")).small().weak());
        }
    }

    fn confirm(&mut self, ui: &mut egui::Ui) {
        let (cleanable, n) = match self.report.as_ref() {
            Some(r) => (r.cleanable(), r.checked_items().len()),
            None => return,
        };
        ui.label(RichText::new(format!("Remove {} of temporary files?", fmt_bytes(cleanable))).size(22.0));
        ui.add_space(8.0);
        ui.label("Your photos, documents and apps are not affected.");
        ui.label("Files go to the Recycle Bin first, so you can bring them back.");
        ui.label(RichText::new(format!("{n} items will be removed.")).weak());
        ui.add_space(16.0);
        let remove = ui.button(RichText::new("Remove files").size(20.0)).clicked();
        let cancel = ui.button("Cancel").clicked();
        if remove {
            self.clean_now();
        } else if cancel {
            self.screen = Screen::Result;
        }
    }

    fn done(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Done.").size(30.0));
        ui.label(RichText::new(format!("{} freed.", fmt_bytes(self.freed))).size(22.0));
        if self.failed > 0 {
            ui.label(RichText::new(format!("{} files were in use and were left alone.", self.failed)).weak());
        }
        ui.add_space(16.0);
        if ui.button("Open Recycle Bin").clicked() {
            let _ = std::process::Command::new("explorer").arg("shell:RecycleBinFolder").spawn();
        }
        if ui.button("Done").clicked() {
            self.report = None;
            self.details = false;
            self.screen = Screen::Home;
        }
    }
}

fn main() -> eframe::Result<()> {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([560.0, 600.0])
            .with_min_inner_size([440.0, 420.0]),
        ..Default::default()
    };
    eframe::run_native("Dustbunny", opts, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}

#[cfg(test)]
mod tests {
    use super::human_ago;

    #[test]
    fn speaks_english_not_a_template() {
        let now = super::core::now();
        assert_eq!(human_ago(now), "just now");
        assert_eq!(human_ago(now - 60), "just now"); // under 90s reads better as "just now"
        assert_eq!(human_ago(now - 100), "1 minute ago");
        assert_eq!(human_ago(now - 240), "4 minutes ago");
        assert_eq!(human_ago(now - 3600), "1 hour ago");
        assert_eq!(human_ago(now - 7200), "2 hours ago");
        assert_eq!(human_ago(now - 86_400), "1 day ago");
    }
}
