//! Design rule checking as Altium has it: the Design Rule Checker dialog
//! (which rules run online and in a batch run, stop after N, an HTML
//! report), Online DRC after every edit, and the PCB Rules and Violations
//! panel (rule classes, rules, violations; a click zooms there). On the
//! board, violating objects are drawn in green with the gap marked.

use eframe::egui::{self, Color32, RichText};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};
use trace_core::drc::{Kind, Violation};
use trace_core::Board;

/// Most violations the core check may return before the kinds switched
/// off are taken out; the list itself stops at `Drc::stop_at`.
const CORE_LIMIT: usize = 20_000;

/// What a background check sends back: the violations, seconds taken,
/// and whether it was a batch run (Run Design Rule Check).
type Found = (Vec<Violation>, f64, bool);

/// The rule classes, as Altium's Rules and Violations panel lists them:
/// every kind, then the Constraint Manager's length rules.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    Kind(Kind),
    Length,
}

pub struct Drc {
    /// The Rules and Violations panel under the board.
    pub open: bool,
    /// The Design Rule Checker dialog.
    pub dialog: bool,
    /// Online DRC: check again after every edit.
    pub live: bool,
    /// Show violations on the board.
    pub markers: bool,
    pub list: Vec<Violation>,
    /// The board revision the list is for; `None` before the first check.
    checked: Option<u64>,
    running: Option<(u64, Receiver<Found>)>,
    took: f64,
    /// The row last clicked.
    pub current: Option<usize>,
    /// Which kinds the online check reports, and which the batch run does.
    pub online: [bool; KINDS.len()],
    pub batch: [bool; KINDS.len()],
    /// Stop when this many violations are found (Altium's default 500).
    pub stop_at: usize,
    /// Write an HTML report when the batch run is done.
    pub report: bool,
    /// The list is from a batch run (until the next edit).
    from_batch: bool,
    /// A batch run was asked for: the report goes to this file.
    want_batch: Option<Option<PathBuf>>,
    /// The report last written.
    pub last_report: Option<PathBuf>,
    /// The panel's selection: a rule class, then a rule by name.
    class: Option<Class>,
    rule: Option<String>,
    /// The board has no clearance rules of its own.
    no_rules: bool,
    /// The problem walk is open: check as if online.
    pub asked: bool,
}

const KINDS: [Kind; Kind::ALL.len()] = Kind::ALL;

/// A row the user clicked: a violation, or a net that fails a length
/// constraint.
pub enum Pick {
    Violation(usize),
    Net(u32),
}

const LENGTH: Color32 = Color32::from_rgb(200, 150, 255);

/// Altium's violation overlay colour.
pub const OVERLAY: Color32 = Color32::from_rgb(92, 226, 110);

pub fn color(kind: Kind) -> Color32 {
    match kind {
        Kind::Short => Color32::from_rgb(255, 70, 70),
        Kind::Clearance => Color32::from_rgb(255, 150, 60),
        Kind::Width => Color32::from_rgb(240, 210, 80),
        Kind::BoardEdge => Color32::from_rgb(255, 120, 200),
        Kind::Keepout => Color32::from_rgb(255, 60, 255),
        Kind::HoleToHole => Color32::from_rgb(230, 230, 230),
        Kind::AnnularRing => Color32::from_rgb(200, 200, 120),
        Kind::HoleSize => Color32::from_rgb(170, 170, 170),
        Kind::MaskSliver => Color32::from_rgb(90, 210, 120),
        Kind::SilkToMask => Color32::from_rgb(240, 240, 160),
        Kind::SilkToSilk => Color32::from_rgb(200, 200, 255),
        Kind::PartClearance => Color32::from_rgb(255, 180, 120),
        Kind::ReturnPath => Color32::from_rgb(80, 220, 230),
        Kind::Crosstalk => Color32::from_rgb(255, 110, 160),
        Kind::ViaStub => Color32::from_rgb(180, 140, 255),
        Kind::Backdrill => Color32::from_rgb(150, 230, 150),
        Kind::WireBond => Color32::from_rgb(255, 200, 60),
        Kind::Height => Color32::from_rgb(255, 160, 220),
        Kind::NetAntennae => Color32::from_rgb(255, 230, 120),
        Kind::SmdToCorner | Kind::SmdNeckDown => Color32::from_rgb(140, 230, 255),
        Kind::ViasUnderSmd | Kind::ViaCount | Kind::ViaStyle => Color32::from_rgb(210, 160, 255),
        Kind::AcuteAngle => Color32::from_rgb(255, 140, 90),
        Kind::Length => Color32::from_rgb(120, 255, 200),
        Kind::Unpoured => Color32::from_rgb(200, 255, 120),
        Kind::MissingLayer => Color32::from_rgb(255, 150, 60),
        Kind::EdgePlating => Color32::from_rgb(255, 190, 90),
        Kind::Unrouted => Color32::from_rgb(120, 180, 255),
    }
}

impl Default for Drc {
    fn default() -> Self {
        Drc {
            open: false,
            dialog: false,
            live: true,
            markers: true,
            list: Vec::new(),
            checked: None,
            running: None,
            took: 0.0,
            current: None,
            online: [true; KINDS.len()],
            batch: [true; KINDS.len()],
            stop_at: 500,
            report: true,
            from_batch: false,
            want_batch: None,
            last_report: None,
            class: None,
            rule: None,
            no_rules: false,
            asked: false,
        }
    }
}

fn kind_index(k: Kind) -> usize {
    KINDS.iter().position(|&x| x == k).unwrap_or(0)
}

impl Drc {
    /// A new board: forget the old results.
    pub fn reset(&mut self) {
        self.list.clear();
        self.checked = None;
        self.running = None;
        self.current = None;
    }

    /// Altium's Reset Error Markers: clears what is shown until the next
    /// check.
    pub fn reset_markers(&mut self) {
        self.list.clear();
        self.current = None;
    }

    /// The board changed in a way the revision number does not show (pours
    /// poured again): check it again.
    pub fn invalidate(&mut self) {
        self.checked = None;
    }

    /// Whether the board checked has no clearance rule, so that a clean
    /// result says little.
    pub fn no_rules(&self) -> bool {
        self.no_rules
    }

    pub fn checking(&self) -> bool {
        self.running.is_some()
    }

    /// The number of violations, once checked.
    pub fn count(&self) -> Option<usize> {
        self.checked.map(|_| self.list.len())
    }

    /// Asks for a batch run (Run Design Rule Check); its report goes to
    /// `report` when given.
    pub fn run_batch(&mut self, report: Option<PathBuf>) {
        self.want_batch = Some(report);
        self.open = true;
    }

    /// Starts a check of `board` at `revision` when one is due: Online is
    /// on (or the panel is open) and the list is older than the board, or
    /// a batch run was asked for. One check runs at a time.
    pub fn tick(&mut self, board: &mut Board, revision: u64, ctx: &egui::Context) {
        if let Some((rev, rx)) = &self.running {
            match rx.try_recv() {
                Ok((list, took, batch)) => {
                    let rev = *rev;
                    self.running = None;
                    let on = if batch { self.batch } else { self.online };
                    self.list = list
                        .into_iter()
                        .filter(|v| on[kind_index(v.kind)])
                        .take(self.stop_at.max(1))
                        .collect();
                    self.took = took;
                    self.checked = Some(rev);
                    self.current = None;
                    self.from_batch = batch;
                    if batch {
                        if let Some(Some(path)) = self.want_batch.take() {
                            let html = report_html(board, &self.list, took);
                            match std::fs::write(&path, html) {
                                Ok(()) => self.last_report = Some(path),
                                Err(_) => self.last_report = None,
                            }
                        }
                        self.want_batch = None;
                    }
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => self.running = None,
            }
        }
        if self.want_batch.is_some() {
            self.run(board, revision, ctx, true);
            return;
        }
        if !(self.live || self.open || self.asked) || self.checked == Some(revision) {
            return;
        }
        self.run(board, revision, ctx, false);
    }

    fn run(&mut self, board: &mut Board, revision: u64, ctx: &egui::Context, batch: bool) {
        self.no_rules = !trace_core::rules::has_clearance(board);
        // A copy without the 3D models, which the check does not need.
        let models = std::mem::take(&mut board.geometry.models);
        let copy = board.clone();
        board.geometry.models = models;
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let t = std::time::Instant::now();
            let list = trace_core::drc::check(&copy, CORE_LIMIT);
            let _ = tx.send((list, t.elapsed().as_secs_f64(), batch));
            ctx.request_repaint();
        });
        self.running = Some((revision, rx));
    }

    /// The Design Rule Checker dialog and the Rules and Violations panel,
    /// as Altium has them; returns what the user clicked. `lengths` are
    /// the nets failing the Constraint Manager's length rules; `report`
    /// is where a batch run's report goes.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        board: &Board,
        lengths: &[(u32, String)],
        report: Option<PathBuf>,
    ) -> Option<Pick> {
        if self.dialog {
            self.dialog_ui(ctx, report);
        }
        if !self.open {
            return None;
        }
        let mut pick = None;
        egui::TopBottomPanel::bottom("drc")
            .resizable(true)
            .default_height(220.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("PCB Rules and Violations").strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .small_button("Close")
                            .on_hover_text("Close (D)")
                            .clicked()
                        {
                            self.open = false;
                        }
                        if ui
                            .small_button("Design Rule Checker…")
                            .on_hover_text(
                                "Which rules are checked online and in a batch run, and the report",
                            )
                            .clicked()
                        {
                            self.dialog = true;
                        }
                    });
                });
                pick = self.body(ui, board, lengths);
            });
        pick
    }

    /// Altium's Design Rule Checker: report options, the rules to check
    /// online and in a batch run, and Run Design Rule Check.
    fn dialog_ui(&mut self, ctx: &egui::Context, report: Option<PathBuf>) {
        let mut open = true;
        egui::Window::new("Design Rule Checker")
            .open(&mut open)
            .default_width(460.0)
            .show(ctx, |ui| {
                ui.label(RichText::new("Report options").strong());
                ui.checkbox(&mut self.report, "Create report file (HTML)");
                ui.horizontal(|ui| {
                    ui.label("Stop when");
                    ui.add(egui::DragValue::new(&mut self.stop_at).range(1..=CORE_LIMIT));
                    ui.label("violations found");
                });
                ui.checkbox(&mut self.live, "Online DRC (check after every edit)");
                ui.add_space(6.0);
                ui.label(RichText::new("Rules to check").strong());
                ui.horizontal(|ui| {
                    if ui.small_button("All online").clicked() {
                        self.online = [true; KINDS.len()];
                    }
                    if ui.small_button("All batch").clicked() {
                        self.batch = [true; KINDS.len()];
                    }
                    if ui.small_button("Electrical only").clicked() {
                        for (i, k) in KINDS.iter().enumerate() {
                            self.online[i] = !k.is_fab();
                            self.batch[i] = !k.is_fab();
                        }
                    }
                });
                egui::Grid::new("drc_rules")
                    .striped(true)
                    .num_columns(4)
                    .show(ui, |ui| {
                        ui.label(RichText::new("Rule").small());
                        ui.label(RichText::new("Category").small());
                        ui.label(RichText::new("Online").small());
                        ui.label(RichText::new("Batch").small());
                        ui.end_row();
                        for (i, k) in KINDS.iter().enumerate() {
                            ui.label(RichText::new(k.label()).color(color(*k)));
                            ui.label(RichText::new(category(*k)).weak());
                            ui.checkbox(&mut self.online[i], "");
                            ui.checkbox(&mut self.batch[i], "");
                            ui.end_row();
                        }
                    });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let busy = self.running.is_some();
                    if ui
                        .add_enabled(!busy, egui::Button::new("Run Design Rule Check"))
                        .clicked()
                    {
                        // The report goes where you say (nothing is written
                        // beside the design files unasked).
                        let to = if self.report {
                            let name = report
                                .as_ref()
                                .and_then(|p| p.file_name())
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| "DRC.html".into());
                            rfd::FileDialog::new()
                                .add_filter("HTML report", &["html"])
                                .set_file_name(name)
                                .save_file()
                        } else {
                            None
                        };
                        self.run_batch(to);
                    }
                    if busy {
                        ui.spinner();
                    }
                });
                if let Some(p) = &self.last_report {
                    ui.label(
                        RichText::new(format!("Report: {}", p.display()))
                            .weak()
                            .small(),
                    );
                }
            });
        if !open {
            self.dialog = false;
        }
    }

    fn body(
        &mut self,
        ui: &mut egui::Ui,
        board: &Board,
        lengths: &[(u32, String)],
    ) -> Option<Pick> {
        let mut pick = None;
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.live, "Online")
                .on_hover_text("Check the board again after every edit");
            ui.checkbox(&mut self.markers, "Show on the board")
                .on_hover_text("Violating objects in green, with the gap");
            ui.separator();
            if self.running.is_some() {
                ui.spinner();
                ui.label("Checking…");
            } else if self.checked.is_some() {
                let n = self.list.len();
                let text = if n == 0 {
                    "No violations".to_string()
                } else if n >= self.stop_at {
                    format!("{n} violations (stopped at {})", self.stop_at)
                } else if n == 1 {
                    "1 violation".to_string()
                } else {
                    format!("{n} violations")
                };
                ui.label(RichText::new(text).strong());
                let how = if self.from_batch { "batch" } else { "online" };
                ui.label(RichText::new(format!("{how}, {:.1} s", self.took)).weak());
            }
            if self.running.is_none() && ui.button("Run Design Rule Check").clicked() {
                self.want_batch = Some(None);
            }
        });
        if self.no_rules {
            ui.label(
                RichText::new(
                    "This board has no clearance rules of its own (Gerber, ODB++ and Allegro boards have none), so only copper of different nets that overlaps is reported. Design > Add the usual rules gives it a set.",
                )
                .weak(),
            );
        }
        ui.separator();
        if self.checked.is_some() && self.list.is_empty() && lengths.is_empty() {
            ui.label("Electrical, manufacturing and length rules all pass.");
            return None;
        }
        // Rule classes | rules of the class | violations, as Altium's panel.
        let mut classes: Vec<(Class, usize)> = KINDS
            .iter()
            .map(|&k| {
                (
                    Class::Kind(k),
                    self.list.iter().filter(|v| v.kind == k).count(),
                )
            })
            .filter(|(c, n)| *n > 0 || matches!(c, Class::Kind(k) if !k.is_fab()))
            .collect();
        classes.push((Class::Length, lengths.len()));
        let mut rules: Vec<(String, usize)> = Vec::new();
        if let Some(Class::Kind(k)) = self.class {
            for v in self.list.iter().filter(|v| v.kind == k) {
                match rules.iter_mut().find(|(r, _)| *r == v.rule) {
                    Some(r) => r.1 += 1,
                    None => rules.push((v.rule.clone(), 1)),
                }
            }
            rules.sort_by_key(|r| std::cmp::Reverse(r.1));
        }
        let h = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(180.0);
                ui.label(RichText::new("Rule classes").small().weak());
                egui::ScrollArea::vertical()
                    .id_salt("drc_classes")
                    .max_height(h - 20.0)
                    .show(ui, |ui| {
                        let all = self.list.len() + lengths.len();
                        if ui
                            .selectable_label(self.class.is_none(), format!("All rules ({all})"))
                            .clicked()
                        {
                            self.class = None;
                            self.rule = None;
                        }
                        for (c, n) in &classes {
                            let (name, col) = match c {
                                Class::Kind(k) => (k.label(), color(*k)),
                                Class::Length => ("Length", LENGTH),
                            };
                            let text = RichText::new(format!("{name} ({n})")).color(if *n > 0 {
                                col
                            } else {
                                Color32::GRAY
                            });
                            if ui.selectable_label(self.class == Some(*c), text).clicked() {
                                self.class = Some(*c);
                                self.rule = None;
                            }
                        }
                    });
            });
            ui.separator();
            if matches!(self.class, Some(Class::Kind(_))) {
                ui.vertical(|ui| {
                    ui.set_width(200.0);
                    ui.label(RichText::new("Rules").small().weak());
                    egui::ScrollArea::vertical()
                        .id_salt("drc_rules_list")
                        .max_height(h - 20.0)
                        .show(ui, |ui| {
                            for (r, n) in &rules {
                                let name = if r.is_empty() { "(no rule)" } else { r };
                                if ui
                                    .selectable_label(
                                        self.rule.as_deref() == Some(r),
                                        format!("{name} ({n})"),
                                    )
                                    .clicked()
                                {
                                    self.rule = Some(r.clone());
                                }
                            }
                        });
                });
                ui.separator();
            }
            ui.vertical(|ui| {
                pick = self.violations(ui, board, lengths, h - 20.0);
            });
        });
        pick
    }

    /// The violations of the class and rule picked.
    fn violations(
        &mut self,
        ui: &mut egui::Ui,
        board: &Board,
        lengths: &[(u32, String)],
        height: f32,
    ) -> Option<Pick> {
        let mut pick = None;
        enum Row {
            V(usize),
            L(usize),
        }
        let mut rows: Vec<Row> = Vec::new();
        if !matches!(self.class, Some(Class::Length)) {
            rows.extend(
                (0..self.list.len())
                    .filter(|&i| {
                        let v = &self.list[i];
                        match self.class {
                            Some(Class::Kind(k)) => {
                                v.kind == k && self.rule.as_ref().is_none_or(|r| *r == v.rule)
                            }
                            _ => true,
                        }
                    })
                    .map(Row::V),
            );
        }
        if matches!(self.class, None | Some(Class::Length)) {
            rows.extend((0..lengths.len()).map(Row::L));
        }
        ui.label(
            RichText::new(format!("Violations ({}) · click to zoom", rows.len()))
                .small()
                .weak(),
        );
        let copper: Vec<String> = board
            .stackup
            .copper_layers()
            .map(|l| l.name.clone())
            .collect();
        let row_h = 20.0;
        egui::ScrollArea::vertical()
            .id_salt("drc_violations")
            .max_height(height)
            .auto_shrink([false, false])
            .show_rows(ui, row_h, rows.len(), |ui, range| {
                for row in &rows[range] {
                    let i = match *row {
                        Row::V(i) => i,
                        Row::L(j) => {
                            let (net, text) = &lengths[j];
                            ui.horizontal(|ui| {
                                ui.add_sized(
                                    [92.0, row_h - 4.0],
                                    egui::Label::new(RichText::new("Length").color(LENGTH)),
                                );
                                if ui
                                    .selectable_label(false, text)
                                    .on_hover_text("Select the net on the board")
                                    .clicked()
                                {
                                    pick = Some(Pick::Net(*net));
                                }
                            });
                            continue;
                        }
                    };
                    let v = &self.list[i];
                    let layer = v
                        .layer
                        .and_then(|l| copper.get(l as usize).cloned())
                        .unwrap_or_default();
                    ui.horizontal(|ui| {
                        ui.add_sized(
                            [92.0, row_h - 4.0],
                            egui::Label::new(RichText::new(v.kind.label()).color(color(v.kind))),
                        );
                        ui.add_sized(
                            [80.0, row_h - 4.0],
                            egui::Label::new(RichText::new(layer).weak()).truncate(),
                        );
                        let text = trace_core::drc::describe(board, v);
                        let sel = self.current == Some(i);
                        if ui
                            .selectable_label(sel, text)
                            .on_hover_text("Show it on the board")
                            .clicked()
                        {
                            self.current = Some(i);
                            pick = Some(Pick::Violation(i));
                        }
                    });
                }
            });
        pick
    }
}

/// Altium's rule category for a kind.
fn category(k: Kind) -> &'static str {
    match k {
        Kind::Short | Kind::Clearance | Kind::Unrouted | Kind::Unpoured => "Electrical",
        Kind::Width | Kind::ViaStyle => "Routing",
        Kind::SmdToCorner | Kind::SmdNeckDown => "SMT",
        Kind::PartClearance | Kind::Height => "Placement",
        Kind::Length | Kind::ViasUnderSmd | Kind::ViaCount => "High speed",
        Kind::ReturnPath | Kind::Crosstalk | Kind::ViaStub | Kind::Backdrill => "Signal integrity",
        _ => "Manufacturing",
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The batch run's report, as Altium's Design Rule Verification Report:
/// a summary by rule, then every violation.
pub fn report_html(board: &Board, list: &[Violation], took: f64) -> String {
    let mut by_rule: Vec<(Kind, String, usize)> = Vec::new();
    for v in list {
        match by_rule
            .iter_mut()
            .find(|(k, r, _)| *k == v.kind && *r == v.rule)
        {
            Some(x) => x.2 += 1,
            None => by_rule.push((v.kind, v.rule.clone(), 1)),
        }
    }
    let copper: Vec<String> = board
        .stackup
        .copper_layers()
        .map(|l| l.name.clone())
        .collect();
    let mut h = String::from(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Design Rule Verification Report</title>\n\
<style>body{font:13px sans-serif;margin:24px;color:#222}table{border-collapse:collapse;margin:8px 0 20px}\
td,th{border:1px solid #bbb;padding:3px 8px;text-align:left}th{background:#e8e8e8}\
.n{text-align:right}h1{font-size:20px}</style></head><body>\n<h1>Design Rule Verification Report</h1>\n",
    );
    h += &format!(
        "<p>Violations: <b>{}</b> · checked in {:.1} s</p>\n<h2>Summary</h2>\n<table><tr><th>Rule</th><th>Category</th><th>Kind</th><th class=n>Count</th></tr>\n",
        list.len(),
        took
    );
    for (k, r, n) in &by_rule {
        h += &format!(
            "<tr><td>{}</td><td>{}</td><td>{}</td><td class=n>{n}</td></tr>\n",
            esc(if r.is_empty() { "(no rule)" } else { r }),
            category(*k),
            k.label()
        );
    }
    h += "</table>\n<h2>Violations</h2>\n<table><tr><th>Kind</th><th>Layer</th><th>X (mil)</th><th>Y (mil)</th><th>Details</th></tr>\n";
    for v in list {
        let layer = v
            .layer
            .and_then(|l| copper.get(l as usize).cloned())
            .unwrap_or_default();
        h += &format!(
            "<tr><td>{}</td><td>{}</td><td class=n>{:.1}</td><td class=n>{:.1}</td><td>{}</td></tr>\n",
            v.kind.label(),
            esc(&layer),
            v.at[0],
            v.at[1],
            esc(&trace_core::drc::describe(board, v))
        );
    }
    h += "</table></body></html>\n";
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_lists_rules_and_violations() {
        let board = Board::default();
        let v = Violation {
            kind: Kind::Clearance,
            layer: None,
            at: [100.0, 200.0],
            nets: [None, None],
            items: [None, None],
            objects: [None, None],
            found: 3.0,
            need: 5.0,
            rule: "Clearance<x>".into(),
        };
        let h = report_html(&board, &[v.clone(), v], 1.5);
        assert!(h.contains("Clearance&lt;x&gt;"), "{h}");
        assert!(h.contains("<td class=n>2</td>"), "{h}");
        assert_eq!(h.matches("<td class=n>100.0</td>").count(), 2);
    }
}
