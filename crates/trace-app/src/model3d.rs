//! The realistic 3D model window: a solved structure (a via, a cut-out)
//! ray cast with copper, plated barrels, antipads and see-through
//! laminate; turned with the mouse, cut open, and painted with the 3D
//! FEM solver's fields (|E|, |H| on the cut, surface current on the
//! copper), animated through the cycle.

use eframe::egui;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use trace_core::farfield::FarField;
use trace_core::fem3d::{self, FieldGrid, Model};
use trace_core::render3d::{self, Overlay, Scene, View};

/// The largest cut-out side (mil) the app opens.
const MAX_SIDE: f64 = 1500.0;

type Solved = Result<Option<FieldGrid>, String>;

#[derive(Clone, Copy)]
enum Export {
    Hfss,
    OpenEms,
    Html,
}

struct Run {
    rx: mpsc::Receiver<Solved>,
    line: Arc<Mutex<String>>,
    stop: Arc<AtomicBool>,
}

pub struct Model3dWindow {
    pub open: bool,
    title: String,
    model: Option<Arc<Model>>,
    scene: Option<Arc<Scene>>,
    fields: Option<Arc<FieldGrid>>,
    view: View,
    cut_on: bool,
    cut_axis: usize,
    cut_at: f64,
    animate: bool,
    phase: f64,
    f_ghz: f64,
    port: usize,
    dof: usize,
    /// Element order: 2, or 1 for a board cut-out (its copper needs many
    /// small elements more than high-order ones).
    order: usize,
    run: Option<Run>,
    note: Option<String>,
    tex: Option<(String, egui::TextureHandle)>,
    /// Frames since the last mouse move: draw finely once it settles.
    still: u32,
    /// An antenna's far-field pattern drawn round it (dB below the peak
    /// over `pattern_db`).
    pattern: Option<Arc<FarField>>,
    show_pattern: bool,
    pattern_db: f64,
    /// Heights are drawn this many times too tall.
    tall: f64,
    /// The mesh to start from, where the model comes with its own.
    start: Option<fem3d::Mesh>,
}

impl Default for Model3dWindow {
    fn default() -> Self {
        Model3dWindow {
            open: false,
            title: String::new(),
            model: None,
            scene: None,
            fields: None,
            // The CAD look (white, green laminate, copper coloured by net),
            // as `trace --render` draws it.
            view: View {
                style: render3d::Style::Cad,
                ..View::default()
            },
            cut_on: true,
            cut_axis: 1,
            cut_at: 0.0,
            animate: false,
            phase: 0.0,
            f_ghz: 6.0,
            port: 0,
            dof: trace_core::fem3d::unknowns_for_memory(200_000),
            order: 2,
            run: None,
            note: None,
            tex: None,
            still: 0,
            pattern: None,
            show_pattern: true,
            tall: 1.0,
            start: None,
            pattern_db: 30.0,
        }
    }
}

impl Model3dWindow {
    /// Shows `model`; `f_ghz` is the frequency offered for the fields.
    pub fn set_model(&mut self, model: Model, title: &str, f_ghz: f64) {
        // Both halves are shown of a model split at a symmetry plane; the
        // solve and the exports keep to the half.
        let sc = Scene::new(&model.whole(), 1.4, 1.0);
        let (ax, at) = sc.default_cut();
        // An antenna is looked at whole, without its box of air.
        self.cut_on = !sc.airy();
        self.view.air = !sc.airy();
        self.tall = 1.0;
        self.start = None;
        self.show_pattern = true;
        self.cut_axis = ax;
        self.cut_at = at;
        self.scene = Some(Arc::new(sc));
        self.model = Some(Arc::new(model));
        self.fields = None;
        self.view.overlay = Overlay::None;
        self.view.phase = None;
        self.title = title.to_string();
        self.f_ghz = f_ghz;
        self.order = 2;
        self.tex = None;
        self.note = None;
        self.pattern = None;
        self.open = true;
    }

    /// Its own starting mesh, already fine: solved on it, in first order.
    pub fn set_start(&mut self, mesh: fem3d::Mesh) {
        (self.start, self.order) = (Some(mesh), 1);
        self.dof = self.dof.max(400_000);
        self.cut_on = false;
    }

    /// Fields solved elsewhere for this very model.
    pub fn set_fields(&mut self, g: &FieldGrid) {
        let Some(m) = &self.model else {
            return;
        };
        self.fields = Some(Arc::new(g.whole(m)));
        self.show_first();
    }

    /// The first overlay once there are fields: |E| on a cut, else the
    /// current on the copper.
    fn show_first(&mut self) {
        if self.view.overlay == Overlay::None {
            self.view.overlay = if self.cut_on { Overlay::E } else { Overlay::J };
            // The pattern would hide it.
            self.show_pattern = false;
            if self.scene.as_ref().is_some_and(|s| s.airy()) {
                self.set_tall(4.0);
            }
        }
        self.tex = None;
    }

    fn set_tall(&mut self, k: f64) {
        if let Some(m) = self.model.as_ref().filter(|_| k != self.tall) {
            self.scene = Some(Arc::new(Scene::stretched(&m.whole(), 1.4, 1.0, k)));
            self.tall = k;
            self.tex = None;
        }
    }

    /// Uncut: a part is looked at from outside.
    pub fn uncut(&mut self) {
        self.cut_on = false;
    }

    /// The whole model, uncut, seen from the board side.
    pub fn whole(&mut self) {
        self.cut_on = false;
        // Cut, it is along the line's middle.
        (self.cut_axis, self.cut_at) = (0, 0.0);
        // Plenty for a picture of the fields, in under two minutes.
        self.dof = self.dof.min(330_000);
        self.view.az = 98.0;
        self.view.zoom = 1.5;
    }

    /// The far-field pattern to draw round the model (an antenna's).
    pub fn set_pattern(&mut self, ff: Option<FarField>) {
        self.pattern = ff.map(Arc::new);
    }

    /// Opens the cut-out `win` (x0, y0, x1, y1 mil) of `board` through
    /// every copper layer; gives the status line to show.
    pub fn open_cutout(
        &mut self,
        board: &trace_core::Board,
        win: [f64; 4],
        what: Option<&str>,
    ) -> (String, bool) {
        self.open_cutout_on(board, win, what, &[])
    }

    /// As `open_cutout`, driving only the ports of the `focus` nets (all
    /// when empty); the other traces leaving the box are terminations.
    fn open_cutout_on(
        &mut self,
        board: &trace_core::Board,
        win: [f64; 4],
        what: Option<&str>,
        focus: &[u32],
    ) -> (String, bool) {
        let (w, h) = ((win[2] - win[0]).abs(), (win[3] - win[1]).abs());
        if w < 5.0 || h < 5.0 {
            return ("The box is too small for a 3D model.".into(), true);
        }
        if w.max(h) > MAX_SIDE {
            return (
                format!(
                    "The box is {w:.0} x {h:.0} mil; draw one up to {MAX_SIDE:.0} mil a side \
                     (the 3D solver meshes everything in it)."
                ),
                true,
            );
        }
        match trace_core::cutout::model(board, win, true, 1.0, focus) {
            Ok((m, parts, _notes)) => {
                let ports = m.ports.iter().filter(|p| !p.passive).count() + m.lumped.len();
                let title = match what {
                    Some(t) => t.to_string(),
                    None => format!("Cut-out {w:.0} x {h:.0} mil"),
                };
                self.set_model(m, &title, 6.0);
                self.order = 1;
                self.dof = self.dof.max(400_000);
                (
                    format!(
                        "{title}: {ports} port(s) ({} part(s) as lumped ports). \
                         Solve fields in the 3D model window.",
                        parts.len()
                    ),
                    false,
                )
            }
            Err(e) => (format!("3D model: {e}"), true),
        }
    }

    /// Opens a cut-out about via `via` and its pair partner.
    pub fn open_via(&mut self, board: &trace_core::Board, via: usize) -> (String, bool) {
        let Some((win, n, pair)) = trace_core::cutout::around_via(board, via, 120.0) else {
            return ("No such via.".into(), true);
        };
        let net = board.geometry.vias[via]
            .net
            .and_then(|n| board.nets.get(n as usize))
            .map_or("no net".to_string(), |n| n.name.clone());
        let title = format!(
            "Via{} of {net}{}",
            if n > 1 { "s" } else { "" },
            if pair { " and its pair" } else { "" }
        );
        let focus = trace_core::cutout::via_nets(board, via);
        self.open_cutout_on(board, win, Some(&title), &focus)
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.open {
            return;
        }
        if let Some(r) = &self.run {
            match r.rx.try_recv() {
                Ok(Ok(g)) => {
                    self.run = None;
                    match g {
                        Some(g) => self.set_fields(&g),
                        None => self.fields = None,
                    }
                }
                Ok(Err(e)) => {
                    self.note = Some(e);
                    self.run = None;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(300));
                }
                Err(_) => self.run = None,
            }
        }
        let mut open = self.open;
        egui::Window::new("3D model")
            .open(&mut open)
            .default_size([900.0, 680.0])
            .resizable(true)
            .show(ctx, |ui| self.body(ui, ctx));
        self.open = open;
    }

    fn body(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(sc) = self.scene.clone() else {
            ui.label("Open a via or a cut-out first.");
            return;
        };
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.cut_on, "Cut open").on_hover_text(
                "Takes away the half of the model on your side of a plane through the \
                 signal via, so the barrel, the pads and the antipads show in section",
            );
            if self.cut_on {
                egui::ComboBox::from_id_salt("m3d-cut")
                    .selected_text(if self.cut_axis == 0 {
                        "across x"
                    } else {
                        "across y"
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.cut_axis, 0, "across x");
                        ui.selectable_value(&mut self.cut_axis, 1, "across y");
                    });
                let (lo, hi) = (sc.lo[self.cut_axis], sc.hi[self.cut_axis]);
                ui.add(
                    egui::Slider::new(&mut self.cut_at, lo..=hi)
                        .suffix(" mil")
                        .max_decimals(1),
                );
            }
            egui::ComboBox::from_id_salt("m3d-style")
                .selected_text(match self.view.style {
                    render3d::Style::Cad => "CAD look",
                    render3d::Style::Dark => "Dark look",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.view.style, render3d::Style::Cad, "CAD look")
                        .on_hover_text(
                            "White with a floor grid, green laminate, ground copper gold                              and each driven net its own colour, a scale bar in mm",
                        );
                    ui.selectable_value(&mut self.view.style, render3d::Style::Dark, "Dark look");
                });
            if self.view.style == render3d::Style::Cad {
                ui.checkbox(&mut self.view.outlines, "Outlines");
            }
            ui.checkbox(&mut self.view.laminate, "Laminate");
            ui.checkbox(&mut self.view.air, "Air box");
            let mut k = self.tall;
            ui.add(
                egui::Slider::new(&mut k, 1.0..=20.0)
                    .step_by(1.0)
                    .prefix("x")
                    .text("height"),
            )
            .on_hover_text("Draws heights too tall, so the layers of a thin board come apart");
            self.set_tall(k);
            ui.checkbox(&mut self.view.shadows, "Shadows");
            if self.pattern.is_some() {
                ui.checkbox(&mut self.show_pattern, "3D pattern")
                    .on_hover_text("The solved far-field gain round the antenna, dB below its peak");
                if self.show_pattern {
                    ui.add(
                        egui::Slider::new(&mut self.pattern_db, 10.0..=50.0)
                            .suffix(" dB")
                            .text("range"),
                    );
                }
            }
            if ui.button("Reset view").clicked() {
                let d = View::default();
                self.view.az = d.az;
                self.view.el = d.el;
                self.view.zoom = d.zoom;
                self.view.pan = d.pan;
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Fields at");
            ui.add(
                egui::DragValue::new(&mut self.f_ghz)
                    .speed(0.1)
                    .range(0.01..=200.0)
                    .suffix(" GHz"),
            );
            let nports = self.model.as_ref().map_or(1, |m| {
                (m.ports.iter().filter(|p| !p.passive).count() + m.lumped.len()).max(1)
            });
            egui::ComboBox::from_id_salt("m3d-port")
                .selected_text(format!("P{} driven", self.port + 1))
                .show_ui(ui, |ui| {
                    for p in 0..nports {
                        ui.selectable_value(&mut self.port, p, format!("P{} driven", p + 1));
                    }
                });
            ui.add(
                egui::DragValue::new(&mut self.dof)
                    .speed(10_000)
                    .range(50_000..=2_000_000)
                    .prefix("up to ")
                    .suffix(" unknowns"),
            )
            .on_hover_text("Mesh limit of the 3D FEM solve: more is finer and slower, and takes more memory (about 6.5 kB each at the peak; the default fits the memory free when Trace started)");
            let busy = self.run.is_some();
            if ui
                .add_enabled(!busy, egui::Button::new("Solve fields (3D FEM)"))
                .clicked()
            {
                self.start(ctx);
            }
            if let Some(r) = &self.run {
                ui.spinner();
                if ui.button("Stop").clicked() {
                    r.stop.store(true, Ordering::Relaxed);
                }
                if let Ok(l) = r.line.lock() {
                    ui.weak(l.as_str());
                }
            }
        });
        if self.fields.is_some() {
            ui.horizontal_wrapped(|ui| {
                for (o, n) in [
                    (Overlay::None, "Geometry"),
                    (Overlay::E, "|E|"),
                    (Overlay::H, "|H|"),
                    (Overlay::J, "Surface current"),
                ] {
                    let r = ui.selectable_value(&mut self.view.overlay, o, n);
                    if r.clicked() && matches!(o, Overlay::E | Overlay::H) {
                        self.cut_on = true;
                    }
                }
                ui.add(
                    egui::Slider::new(&mut self.view.range_db, 10.0..=80.0)
                        .suffix(" dB")
                        .text("range"),
                );
                if self.view.overlay != Overlay::None {
                    let name = if self.view.overlay == Overlay::J {
                        "Flow lines"
                    } else {
                        "Arrows"
                    };
                    ui.checkbox(&mut self.view.vectors, name).on_hover_text(
                        "Vector plot: E or H arrows on the cut (dot: out of the face, cross: \
                         into it), or current-flow lines on the copper; at the phase shown \
                         (0 deg in magnitude mode). Animate to watch them through a cycle.",
                    );
                }
                ui.checkbox(&mut self.animate, "Animate");
                let mut inst = self.view.phase.is_some();
                if ui.checkbox(&mut inst, "Instant").changed() {
                    self.view.phase = inst.then_some(self.phase);
                }
                if inst && !self.animate {
                    ui.add(egui::Slider::new(&mut self.phase, 0.0..=360.0).suffix(" deg"));
                    self.view.phase = Some(self.phase);
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Export");
            if ui
                .button("HFSS script…")
                .on_hover_text(
                    "An HFSS IronPython script that builds this model (materials,                      boundaries, ports) with an adaptive setup at the field frequency and                      a sweep to it: Tools > Run Script in ANSYS Electronics Desktop",
                )
                .clicked()
            {
                self.export(Export::Hfss);
            }
            if ui
                .button("openEMS script…")
                .on_hover_text(
                    "An openEMS (FDTD) Python script of this model: run it with python; it                      writes NAME_openems.sNp beside itself",
                )
                .clicked()
            {
                self.export(Export::OpenEms);
            }
            if ui
                .button("3D page (HTML)…")
                .on_hover_text("This model in a page any browser turns and cuts open")
                .clicked()
            {
                self.export(Export::Html);
            }
        });
        if let Some(n) = &self.note {
            ui.colored_label(egui::Color32::from_rgb(230, 120, 100), n);
        }
        if self.animate && self.fields.is_some() {
            self.phase = (self.phase + 7.5) % 360.0;
            self.view.phase = Some(self.phase);
            ctx.request_repaint_after(std::time::Duration::from_millis(40));
        }
        self.view.cut = self.cut_on.then_some((self.cut_axis, self.cut_at));
        self.view.title = self.title.clone();
        // The picture: drag to turn, right-drag to move, wheel to zoom.
        let avail = ui.available_size() - egui::vec2(0.0, 26.0);
        let size = egui::vec2(avail.x.max(200.0), avail.y.max(150.0));
        let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
        let mut moved = false;
        if resp.dragged_by(egui::PointerButton::Primary) {
            let d = resp.drag_delta();
            self.view.az -= d.x as f64 * 0.4;
            self.view.el = (self.view.el + d.y as f64 * 0.4).clamp(-89.0, 89.0);
            moved = true;
        }
        if resp.dragged_by(egui::PointerButton::Secondary)
            || resp.dragged_by(egui::PointerButton::Middle)
        {
            let d = resp.drag_delta();
            let k = 2.0 / (self.view.zoom * size.y as f64);
            self.view.pan[0] -= d.x as f64 * k;
            self.view.pan[1] += d.y as f64 * k;
            moved = true;
        }
        if resp.hovered() {
            let s = ui.input(|i| i.smooth_scroll_delta.y);
            if s != 0.0 {
                self.view.zoom = (self.view.zoom * (1.0 + s as f64 * 0.002)).clamp(0.2, 40.0);
                moved = true;
            }
        }
        if moved || self.animate {
            self.still = 0;
        } else {
            self.still = self.still.saturating_add(1);
        }
        let quick = self.still < 2;
        let ppp = ctx.pixels_per_point();
        let mut v = self.view.clone();
        let scale = if quick { 0.5 } else { 1.0 };
        v.w = ((size.x * ppp) as f64 * scale) as usize;
        v.h = ((size.y * ppp) as f64 * scale) as usize;
        v.samples = if quick { 1 } else { 2 };
        v.shadows = v.shadows && !quick;
        let key = format!(
            "{v:?}{}{:?}",
            self.tall,
            self.fields.as_ref().map(|f| Arc::as_ptr(f) as usize)
        );
        if self.tex.as_ref().is_none_or(|t| t.0 != key) {
            let pic = render3d::render(&sc, self.fields.as_deref(), &v);
            let ci = egui::ColorImage::from_rgb([pic.w, pic.h], &pic.rgb);
            let tex = ctx.load_texture("model3d", ci, egui::TextureOptions::LINEAR);
            self.tex = Some((key, tex));
        }
        if quick && !moved {
            // Settle into the fine picture.
            ctx.request_repaint();
        }
        if let Some((_, t)) = &self.tex {
            ui.painter().image(
                t.id(),
                rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        }
        if let (Some(ff), true) = (&self.pattern, self.show_pattern) {
            let model = self.model.as_deref();
            draw_pattern(
                ui.painter(),
                rect,
                &sc,
                &self.view,
                ff,
                self.pattern_db,
                model,
            );
        }
        ui.horizontal(|ui| {
            ui.weak("Drag to turn, right-drag to move, wheel to zoom.");
            if ui.button("Save picture (PNG)…").clicked() {
                if let Some(p) = rfd::FileDialog::new()
                    .add_filter("PNG", &["png"])
                    .set_file_name("model3d.png")
                    .save_file()
                {
                    let mut v = self.view.clone();
                    v.w = 1800;
                    v.h = 1200;
                    v.samples = 3;
                    let pic = render3d::render(&sc, self.fields.as_deref(), &v);
                    let _ = std::fs::write(p, trace_core::emfield::png(&pic));
                }
            }
            if ui
                .button("Save animation (GIF)…")
                .on_hover_text(
                    "The field through one cycle, or one turn around the model without fields",
                )
                .clicked()
            {
                if let Some(p) = rfd::FileDialog::new()
                    .add_filter("GIF", &["gif"])
                    .set_file_name("model3d.gif")
                    .save_file()
                {
                    let mut v = self.view.clone();
                    v.w = 800;
                    v.h = 540;
                    v.samples = 1;
                    let fr = render3d::frames(&sc, self.fields.as_deref(), &v, 24);
                    let _ = std::fs::write(p, trace_core::emfield::gif_adaptive(&fr, 8));
                }
            }
            if let Some(f) = &self.fields {
                ui.weak(format!(
                    "Fields: {:.2} GHz, {} driven, grid {:.2} mil",
                    f.f_ghz,
                    f.port,
                    f.h / 25.4e-6
                ));
            }
        });
    }

    /// Writes the model as an HFSS or openEMS script or a 3D page, to a
    /// file the user picks; problems go to the note line.
    fn export(&mut self, kind: Export) {
        let Some(model) = self.model.clone() else {
            return;
        };
        let (filter, ext, name) = match kind {
            Export::Hfss => ("HFSS script", "py", "model_hfss.py"),
            Export::OpenEms => ("openEMS script", "py", "model_openems.py"),
            Export::Html => ("3D page", "html", "model3d.html"),
        };
        let Some(path) = rfd::FileDialog::new()
            .add_filter(filter, &[ext])
            .set_file_name(name)
            .save_file()
        else {
            return;
        };
        let f = self.f_ghz;
        // Adapt at the field frequency; sweep up to it (60 points).
        let setup = fem3d::Setup {
            f_adapt: f,
            sweep: (1..=60).map(|i| f * i as f64 / 60.0).collect(),
            max_unknowns: self.dof,
            order: self.order,
            ..fem3d::Setup::default()
        };
        let title = format!("Trace {}", self.title);
        let out: Result<(String, Vec<String>), String> = match kind {
            Export::Hfss => {
                let e = trace_core::hfss::script(&model, &setup, &title);
                Ok((e.script, e.notes))
            }
            Export::OpenEms => {
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("model")
                    .to_string();
                trace_core::openems3d::script(&model, &setup, &title, &stem)
                    .map(|e| (e.script, e.notes))
            }
            Export::Html => Ok((trace_core::view3d::html(&model, &title), Vec::new())),
        };
        self.note = Some(match out {
            Ok((text, notes)) => match std::fs::write(&path, text) {
                Ok(()) if notes.is_empty() => format!("Wrote {}", path.display()),
                Ok(()) => format!("Wrote {}. {}", path.display(), notes.join(" ")),
                Err(e) => format!("{}: {e}", path.display()),
            },
            Err(e) => e,
        });
    }

    fn start(&mut self, ctx: &egui::Context) {
        let Some(model) = self.model.clone() else {
            return;
        };
        let f = self.f_ghz;
        let setup = fem3d::Setup {
            f_adapt: f,
            sweep: vec![f],
            max_unknowns: self.dof,
            order: self.order,
            start: self.start.clone(),
            fields: Some(fem3d::FieldAsk {
                f_ghz: f,
                port: self.port,
                points: 1_200_000,
                weights: Vec::new(),
                each: None,
                planes: Vec::new(),
            }),
            ..fem3d::Setup::default()
        };
        let (tx, rx) = mpsc::channel();
        let line = Arc::new(Mutex::new("meshing".to_string()));
        let stop = Arc::new(AtomicBool::new(false));
        let (l2, s2, c) = (line.clone(), stop.clone(), ctx.clone());
        std::thread::spawn(move || {
            let r = fem3d::solve(&model, &setup, |m| {
                if let Ok(mut l) = l2.lock() {
                    *l = m.to_string();
                }
                c.request_repaint();
                !s2.load(Ordering::Relaxed)
            })
            .map(|s| s.fields);
            let _ = tx.send(r);
            c.request_repaint();
        });
        self.note = None;
        self.run = Some(Run { rx, line, stop });
    }
}

/// Gain from -`range` dB (blue) to the peak (red).
fn gain_colour(t: f64) -> [f64; 3] {
    let t = t.clamp(0.0, 1.0);
    let stops = [
        [0.10, 0.20, 0.85],
        [0.10, 0.75, 0.90],
        [0.30, 0.85, 0.30],
        [0.95, 0.85, 0.15],
        [0.90, 0.15, 0.10],
    ];
    let x = t * (stops.len() - 1) as f64;
    let i = (x.floor() as usize).min(stops.len() - 2);
    let f = x - i as f64;
    std::array::from_fn(|k| stops[i][k] * (1.0 - f) + stops[i + 1][k] * f)
}

/// Draws `ff`'s pattern over the picture in `rect` as a see-through
/// surface: radius and colour by gain over `range` dB below the peak,
/// about the model's origin (where the antennas sit), sized to the model.
fn draw_pattern(
    painter: &egui::Painter,
    rect: egui::Rect,
    sc: &Scene,
    view: &View,
    ff: &FarField,
    range: f64,
    model: Option<&Model>,
) {
    let (nt, np) = (ff.theta.len(), ff.phi.len());
    if nt < 2 || np < 2 {
        return;
    }
    let umax = ff.u.iter().cloned().fold(0.0, f64::max);
    if umax <= 0.0 {
        return;
    }
    // Every 5 degrees or so.
    let step = |a: &[f64]| ((5.0 / (a[1] - a[0]).abs().max(1e-6)).round() as usize).max(1);
    let it: Vec<usize> = (0..nt).step_by(step(&ff.theta)).chain([nt - 1]).collect();
    let mut ip: Vec<usize> = (0..np).step_by(step(&ff.phi)).collect();
    // Closed in φ when the cut goes round.
    let span = ff.phi[np - 1] - ff.phi[0] + (ff.phi[1] - ff.phi[0]);
    let wrap = (span - 360.0).abs() < 1e-3;
    if !wrap && ip.last() != Some(&(np - 1)) {
        ip.push(np - 1);
    }
    let centre = match model {
        Some(m) if (0..3).all(|a| m.lo[a] <= 0.0 && m.hi[a] >= 0.0) => [0.0; 3],
        _ => sc.centre(),
    };
    let big = 0.6 * sc.radius();
    let mut pts = Vec::with_capacity(it.len() * ip.len());
    let mut level = Vec::with_capacity(pts.capacity());
    for &i in &it {
        for &j in &ip {
            let k = i * np + j;
            let db = 10.0 * (ff.u[k] / umax).max(1e-30).log10();
            let t = ((db + range) / range).clamp(0.0, 1.0);
            let (th, ph) = (ff.theta[i].to_radians(), ff.phi[j].to_radians());
            let r = big * (0.02 + 0.98 * t);
            pts.push([
                centre[0] + r * th.sin() * ph.cos(),
                centre[1] + r * th.sin() * ph.sin(),
                centre[2] + r * th.cos(),
            ]);
            level.push(t);
        }
    }
    let mut v = view.clone();
    v.w = (rect.width() * 4.0) as usize;
    v.h = (rect.height() * 4.0) as usize;
    let at = render3d::project(sc, &v, &pts);
    let (sx, sy) = (
        rect.width() as f64 / v.w as f64,
        rect.height() as f64 / v.h as f64,
    );
    let (ni, nj) = (it.len(), ip.len());
    let cols = if wrap { nj } else { nj - 1 };
    let mut tris: Vec<(f64, [usize; 3])> = Vec::new();
    for a in 0..ni - 1 {
        for b in 0..cols {
            let q = [
                a * nj + b,
                a * nj + (b + 1) % nj,
                (a + 1) * nj + (b + 1) % nj,
                (a + 1) * nj + b,
            ];
            for t in [[q[0], q[1], q[2]], [q[0], q[2], q[3]]] {
                if let (Some(p0), Some(p1), Some(p2)) = (at[t[0]], at[t[1]], at[t[2]]) {
                    tris.push(((p0.1 + p1.1 + p2.1) / 3.0, t));
                }
            }
        }
    }
    // Far first.
    tris.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut mesh = egui::Mesh::default();
    for (_, t) in &tris {
        for &k in t {
            let (xy, _) = at[k].unwrap_or(([0.0, 0.0], 0.0));
            let c = gain_colour(level[k]);
            let col = egui::Color32::from_rgba_unmultiplied(
                (c[0] * 255.0) as u8,
                (c[1] * 255.0) as u8,
                (c[2] * 255.0) as u8,
                90,
            );
            let pos = egui::pos2(
                rect.left() + (xy[0] * sx) as f32,
                rect.top() + (xy[1] * sy) as f32,
            );
            mesh.colored_vertex(pos, col);
        }
        let n = mesh.vertices.len() as u32;
        mesh.add_triangle(n - 3, n - 2, n - 1);
    }
    painter.with_clip_rect(rect).add(egui::Shape::mesh(mesh));
    let k = ff.peak();
    painter.text(
        rect.left_bottom() + egui::vec2(8.0, -44.0),
        egui::Align2::LEFT_TOP,
        format!(
            "Pattern {:.2} GHz: peak {:.1} dBi at θ {:.0}°, φ {:.0}°; {range:.0} dB range",
            ff.f_ghz,
            10.0 * ff.gain(k).max(1e-30).log10(),
            ff.theta[k / np],
            ff.phi[k % np]
        ),
        egui::FontId::proportional(13.0),
        egui::Color32::from_gray(40),
    );
}
