//! The menu bar in Altium Designer's order: File, Edit, View, Project,
//! Place, Design, Tools, Route, Reports, Window, Help. Every command Trace
//! has is in one of them.

use crate::modes::{Entry, HARVEST};
use crate::{router, App, ExportKind, Tool};
use eframe::egui::{self, RichText};

/// A menu item: enabled or greyed, with its key and a hover note. True when
/// clicked; the menu closes.
fn item(ui: &mut egui::Ui, on: bool, label: &str, key: &str, tip: &str) -> bool {
    // The command search reads the menus, or runs one of their items.
    let read = HARVEST.with(|h| {
        let mut h = h.borrow_mut();
        let h = h.as_mut()?;
        let path = h.path.join(" > ");
        let hit = on && h.run.as_ref().is_some_and(|r| r.0 == path && r.1 == label);
        if hit {
            h.run = None;
        }
        h.found.push(Entry {
            path,
            label: label.into(),
            key: key.into(),
            tip: tip.into(),
            on,
        });
        Some(hit)
    });
    if let Some(hit) = read {
        return hit;
    }
    let mut b = egui::Button::new(label);
    if !key.is_empty() {
        b = b.shortcut_text(key);
    }
    let mut r = ui.add_enabled(on, b);
    if !tip.is_empty() {
        r = r.on_hover_text(tip);
    }
    if r.clicked() {
        ui.close_menu();
        true
    } else {
        false
    }
}

/// A menu, or a menu in a menu; read at once for the command search.
fn sub(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    let reading = HARVEST.with(|h| {
        let mut h = h.borrow_mut();
        h.as_mut().map(|h| h.path.push(title.into())).is_some()
    });
    if reading {
        body(ui);
        HARVEST.with(|h| {
            if let Some(h) = h.borrow_mut().as_mut() {
                h.path.pop();
            }
        });
    } else {
        ui.menu_button(title, body);
    }
}

impl App {
    pub(crate) fn menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        egui::menu::bar(ui, |ui| self.menus(ui, ctx));
    }

    pub(crate) fn menus(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        {
            let has = self.scene.is_some();
            sub(ui, "File", |ui| self.file_menu(ui, ctx, has));
            sub(ui, "Edit", |ui| self.edit_menu(ui, has));
            sub(ui, "View", |ui| self.view_menu(ui, ctx, has));
            sub(ui, "Project", |ui| self.project_menu(ui, has));
            sub(ui, "Place", |ui| self.place_menu(ui, has));
            sub(ui, "Design", |ui| self.design_menu(ui, has));
            sub(ui, "Tools", |ui| self.tools_menu(ui, has));
            sub(ui, "Route", |ui| self.route_menu(ui, has));
            sub(ui, "Reports", |ui| self.reports_menu(ui, has));
            sub(ui, "Window", |ui| self.window_menu(ui, has));
            sub(ui, "Help", |ui| {
                if item(ui, true, "Keyboard shortcuts", "", "") {
                    self.studio.keys_open = true;
                }
                if item(ui, true, "Home page", "", "") {
                    self.go_home();
                }
                ui.separator();
                ui.label(concat!(
                    "Trace Studio ",
                    env!("CARGO_PKG_VERSION"),
                    ", open-source PCB design"
                ));
                ui.label(RichText::new("Opens Altium .PrjPcb, .PcbDoc, .SchDoc, .PcbLib and .IntLib,\nAllegro .brd (16.0 and newer), Gerber and drill files and ODB++.\nSaves Trace, KiCad and Altium boards.").weak());
            });
        }
    }

    fn file_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, has: bool) {
        sub(ui, "New", |ui| self.new_menu(ui));
        if item(
            ui,
            true,
            "Open…",
            "Ctrl+O",
            "A project, board, schematic or library",
        ) {
            self.open_dialog();
        }
        if item(ui, true, "Open Gerber or ODB++ folder…", "", "") {
            self.open_folder_dialog();
        }
        sub(ui, "Recent documents", |ui| {
            if self.recent.is_empty() {
                ui.label(RichText::new("No recent documents").weak());
            }
            for p in self.recent.clone() {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if ui
                    .button(name)
                    .on_hover_text(p.display().to_string())
                    .clicked()
                {
                    ui.close_menu();
                    self.open(p);
                }
            }
        });
        ui.separator();
        if item(
            ui,
            has,
            "Save board",
            "Ctrl+S",
            "In its Trace board file; asks where the first time",
        ) {
            self.save_board();
        }
        if item(
            ui,
            !self.schem.is_empty(),
            "Save schematic",
            "",
            "All its sheets in one Trace schematic file",
        ) {
            self.go_schematic();
            self.schem.command(crate::schview::SchCmd::Save);
        }
        if item(ui, has, "Save as Trace board…", "", "") {
            self.save_as();
        }
        if item(ui, has, "Save as Altium board…", "", "") {
            self.save_altium();
        }
        if item(ui, has, "Save as KiCad board…", "", "") {
            self.save_kicad();
        }
        ui.separator();
        ui.add_enabled_ui(has, |ui| {
            sub(ui, "Fabrication outputs", |ui| {
                if item(ui, true, "Gerber, drill and BOM…", "", "Fabrication Outputs: Gerber X2 or X1 per layer, Excellon drill, IPC-356, BOM and pick and place, with a read-back check, in one zip") {
                    self.fab.open_window();
                }
                if item(ui, true, "ODB++…", "", "One ODB++ job (.tgz): every layer, the drills, the parts, the nets and the stack-up") {
                    self.export_odb();
                }
                if item(ui, true, "IPC-2581…", "", "One IPC-2581 revision C file: layers, drills, stack-up, parts, nets and BOM") {
                    self.export_file(ExportKind::Ipc2581);
                }
                if item(ui, true, "Fabrication drawing (PDF)…", "", "Outline with drill symbols and dimensions, drill table, notes and the stack-up (A3)") {
                    self.export_file(ExportKind::FabDrawing);
                }
            });
            sub(ui, "Assembly outputs", |ui| {
                if item(ui, true, "Assembly drawing (PDF)…", "", "Top and bottom views with part bodies, designators and pin 1 marks, then the parts list (A3)") {
                    self.export_assembly();
                }
            });
            if item(ui, true, "Run Script…", "", "Design by script: [pcb] placement, [sch] sheet edits, [cmd] command-line commands, one undo step a section") {
                self.script.open = true;
            }
            if item(ui, has, "Output Job…", "", "A saved set of outputs made in one go: Gerber, drill, IPC-356, drawings, ODB++, IPC-2581, BOM, pick and place, STEP, DXF") {
                if let Some(scene) = &self.scene {
                    self.jobs.open_for(&scene.board);
                }
            }
            sub(ui, "Import", |ui| {
                if item(ui, true, "DXF…", "", "A mechanical drawing: the board's shape and cutouts, or lines on a layer") {
                    self.import_dxf();
                }
            });
            sub(ui, "Export", |ui| {
                if item(ui, true, "STEP (3D)…", "", "The board solid with its holes and the parts, for mechanical CAD") {
                    self.export_file(ExportKind::Step);
                }
                if item(ui, true, "DXF…", "", "Every layer as a DXF layer, in millimetres") {
                    self.export_file(ExportKind::Dxf);
                }
            });
        });
        ui.separator();
        if item(ui, true, "Exit", "Alt+F4", "") {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn edit_menu(&mut self, ui: &mut egui::Ui, has: bool) {
        let undo = self
            .router
            .history
            .undo_label()
            .map(|l| format!("Undo {l}"));
        if item(
            ui,
            undo.is_some(),
            undo.as_deref().unwrap_or("Undo"),
            "Ctrl+Z",
            "",
        ) {
            self.undo();
        }
        let redo = self
            .router
            .history
            .redo_label()
            .map(|l| format!("Redo {l}"));
        if item(
            ui,
            redo.is_some(),
            redo.as_deref().unwrap_or("Redo"),
            "Ctrl+Y",
            "",
        ) {
            self.redo();
        }
        ui.separator();
        let any = !self.edit.sel.is_empty();
        if item(ui, any, "Cut", "Ctrl+X", "") {
            self.copy_sel(true);
        }
        if item(ui, any, "Copy", "Ctrl+C", "") {
            self.copy_sel(false);
        }
        if item(
            ui,
            has && self.edit.clip.is_some(),
            "Paste",
            "Ctrl+V",
            "Pasted parts get new designators and no nets",
        ) {
            self.paste_clip();
        }
        if item(
            ui,
            any,
            "Array…",
            "",
            "Copies in rows and columns, or round a circle",
        ) {
            self.open_array();
        }
        let part = !self.edit.sel.parts.is_empty();
        if item(
            ui,
            part,
            "Lock",
            "",
            "The selected parts do not move, turn or get deleted",
        ) {
            self.lock_sel(true);
        }
        if item(ui, part, "Unlock", "", "") {
            self.lock_sel(false);
        }
        if item(ui, any, "Delete", "Del", "") {
            self.delete_sel();
        }
        if item(
            ui,
            self.picked.is_some() && !any,
            "Delete clicked track",
            "Del",
            "",
        ) {
            self.delete_picked();
        }
        ui.separator();
        if item(ui, has, "Select all", "Ctrl+A", "") {
            self.select_all();
        }
        let parts = self.edit.sel.parts.len();
        if item(
            ui,
            has && parts >= 2,
            "Make union",
            "",
            "The selected parts move as one from now on (Altium's union)",
        ) {
            self.union_sel(true);
        }
        if item(
            ui,
            has && parts >= 1,
            "Break union",
            "",
            "The unions the selected parts are in come apart",
        ) {
            self.union_sel(false);
        }
        if item(
            ui,
            has,
            "Snippets…",
            "",
            "Saved selections: keep what is selected, place one on the board",
        ) {
            self.snips.open = true;
        }
        ui.separator();
        if item(ui, any, "Rotate selection 90°", "Ctrl+R", "") {
            self.rotate_sel(90.0);
        }
        ui.add_enabled_ui(any, |ui| {
            sub(ui, "Align", |ui| {
                for (k, how) in trace_core::select::Align::ALL.into_iter().enumerate() {
                    if k == 4 || k == 6 {
                        ui.separator();
                    }
                    if ui.button(how.label()).clicked() {
                        ui.close_menu();
                        self.align_sel(how);
                    }
                }
            });
        });
        if item(
            ui,
            has,
            "Part labels…",
            "",
            "Puts designators beside their parts, clear of pads and one another",
        ) {
            self.labels.open = true;
        }
        ui.separator();
        if item(
            ui,
            has,
            "Find a net or part",
            "",
            "Type in the Navigator panel's search box",
        ) {
            self.studio.show(crate::studio::Pane::Navigator);
        }
        if item(ui, has, "Find Similar Objects…", "Shift+F", "Select everything like the selected part, track, arc or via: same net, layer, width, footprint…") {
            self.find_similar();
        }
        if item(
            ui,
            has,
            "PCB Filter (query)…",
            "",
            "Select by a query such as IsVia And HoleSize < 8mil",
        ) {
            self.studio.show(crate::studio::Pane::Filter);
        }
        sub(ui, "Selection memory", |ui| {
            ui.label(
                RichText::new("Ctrl+1..8 stores the selection, Alt+1..8 brings it back").weak(),
            );
            for n in 0..8 {
                let what = self.panes.memory[n].as_ref().map(|s| s.describe());
                if item(
                    ui,
                    what.is_some(),
                    &format!("{}: {}", n + 1, what.as_deref().unwrap_or("empty")),
                    &format!("Alt+{}", n + 1),
                    "",
                ) {
                    if let Some(s) = self.panes.memory[n].clone() {
                        self.edit.sel = s;
                        if let Some(scene) = &self.scene {
                            self.edit.sel.keep_valid(&scene.board);
                        }
                    }
                }
            }
        });
    }

    fn view_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, has: bool) {
        let board = has && !self.mode_sch && !self.mode_fp;
        if item(ui, has, "Fit document", "F", "") {
            self.go_board();
            self.needs_fit = true;
        }
        if item(ui, board, "Zoom in", "", "") {
            self.zoom_by(1.5);
        }
        if item(ui, board, "Zoom out", "", "") {
            self.zoom_by(1.0 / 1.5);
        }
        if item(ui, board, "Colors…", "Ctrl+F5", "") {
            self.colors_open = true;
        }
        if ui
            .checkbox(&mut self.studio.allegro, "Layer focus (modes)")
            .on_hover_text(
                "Draw the board as Allegro does: solid colours on black, grid dots (F10), \
                 F2 fit, F11/F12 zoom, F6 done, F9 cancel, a command line and the Find panel",
            )
            .changed()
        {
            if self.studio.allegro {
                self.studio.show(crate::studio::Pane::Find);
            }
            ui.close_menu();
        }
        if item(
            ui,
            board,
            if self.view.flip {
                "View from top"
            } else {
                "View from bottom"
            },
            "B",
            "",
        ) {
            self.view.flip = !self.view.flip;
            self.needs_fit = true;
        }
        ui.separator();
        if item(ui, has, "2D layout", "", "") {
            self.go_board();
            self.mode3d = false;
        }
        if item(
            ui,
            has,
            "3D layout",
            "3",
            "The assembled board with its part models",
        ) {
            self.go_board();
            self.mode3d = true;
        }
        use crate::split::With;
        for (with, name, tip) in [
            (
                With::Layer,
                "Split: two layers",
                "Two layers side by side that move together",
            ),
            (
                With::Solid,
                "Split: 2D and 3D",
                "The layout and the assembled board side by side, moving together",
            ),
        ] {
            if item(ui, board, name, "\\", tip) {
                let on = self.split.with == Some(with);
                self.split_with((!on).then_some(with));
            }
        }
        let via = self.edit.sel.vias.iter().next().copied();
        if item(
            ui,
            board && via.is_some(),
            "3D model of the selected via",
            "",
            "A cut-out about the via (and its pair partner) through every layer; \
             right-click a via on the board for the same",
        ) {
            if let (Some(v), Some(scene)) = (via, &self.scene) {
                self.message = Some(self.model3d.open_via(&scene.board, v));
            }
        }
        if item(
            ui,
            board,
            "3D model of an area…",
            "",
            "Drag a box on the board; it opens as a 3D cut-out through every layer",
        ) {
            self.go_board();
            self.mode3d = false;
            self.box3d = true;
            self.message = Some((
                "Drag a box over the area to see in 3D (Escape cancels).".into(),
                false,
            ));
        }
        if item(
            ui,
            board,
            if self.single.is_some() {
                "All layers"
            } else {
                "Single layer mode"
            },
            "Shift+S",
            "",
        ) {
            let on = self.single.is_none();
            self.set_single(on);
        }
        ui.separator();
        sub(ui, "Connection lines", |ui| {
            for w in crate::airlines::Which::ALL {
                if ui
                    .radio_value(&mut self.air.which, w, w.label())
                    .on_hover_text("What is still to be connected (N)")
                    .clicked()
                {
                    ui.close_menu();
                }
            }
        });
        sub(ui, "Panels", |ui| self.panels_menu(ui));
        if item(
            ui,
            has,
            "Differential pairs table",
            if self.show_pairs { "on" } else { "off" },
            "Every pair's lengths, skew and state, under the board",
        ) {
            self.show_pairs = !self.show_pairs;
        }
        ui.separator();
        if item(
            ui,
            true,
            if self.studio.mm {
                "Units: switch to mil"
            } else {
                "Units: switch to mm"
            },
            "Q",
            "",
        ) {
            self.studio.mm = !self.studio.mm;
        }
        sub(ui, "Theme", |ui| {
            for (dark, name) in [(true, "Dark"), (false, "Light")] {
                if ui.radio(self.studio.dark == dark, name).clicked() {
                    ui.close_menu();
                    self.studio.dark = dark;
                    crate::studio::apply_theme(ctx, dark);
                }
            }
        });
    }

    fn project_menu(&mut self, ui: &mut egui::Ui, has: bool) {
        if item(ui, true, "Multi-board…", "", "Boards that make one product: where each sits, which connectors mate; check the nets across them") {
            let current = self.scene.as_ref().map(|s| s.path.clone());
            self.multi.open_with(current.as_deref());
        }
        if item(ui, !self.schem.is_empty(), "Schematic sheets", "S", "Annotate, check (ERC), wire and Update PCB are in the Navigator panel while a sheet shows") {
            self.go_schematic();
        }
        if item(
            ui,
            has || !self.fped.is_empty(),
            "Footprint library",
            "",
            "The board's footprints, or open a .PcbLib or .tracelib",
        ) {
            self.studio.home = false;
            if !self.mode_fp {
                self.open_footprints();
            }
        }
        if item(
            ui,
            has,
            "Assembly variants…",
            "",
            "Parts left off or changed in each build of the board",
        ) {
            self.variants.open = true;
        }
        if item(
            ui,
            has,
            "Compare with another version…",
            "",
            "What changed between this board and another file of it: parts, nets, routing, rules, stack-up",
        ) {
            self.compare.open = true;
        }
        ui.separator();
        if item(ui, true, "Projects panel", "", "") {
            self.studio.show(crate::studio::Pane::Projects);
        }
    }

    /// The Place menu over a sheet.
    fn place_on_sheet_menu(&mut self, ui: &mut egui::Ui) {
        use crate::schview::SchTool as T;
        if item(
            ui,
            true,
            "Part…",
            "",
            "From the standard parts or an open library",
        ) {
            self.schem.place_part();
        }
        for group in [
            &[
                ("Wire", "W", T::Wire),
                ("Bus", "B", T::Bus),
                ("Bus entry", "", T::BusEntry),
            ][..],
            &[
                ("Power port", "G", T::Power),
                ("Net label", "N", T::Label),
                ("Port", "", T::Port),
                ("Sheet symbol", "", T::SheetSymbol),
            ],
            &[
                ("Harness connector", "", T::Harness),
                ("Signal harness", "", T::SignalHarness),
            ],
            &[
                ("Net class and rules (directive)", "", T::Directive),
                ("No ERC", "", T::NoErc),
            ],
            &[
                ("Text", "", T::Text),
                ("Line", "", T::Line),
                ("Rectangle", "", T::Rect),
                ("Ellipse", "", T::Ellipse),
            ],
        ] {
            ui.separator();
            for &(name, key, tool) in group {
                if item(ui, true, name, key, "") {
                    self.schem.use_tool(tool);
                }
            }
        }
    }

    fn place_menu(&mut self, ui: &mut egui::Ui, has: bool) {
        if self.mode_sch && !self.mode_fp && !self.studio.home && !self.schem.is_empty() {
            self.place_on_sheet_menu(ui);
            return;
        }
        if item(ui, has, "Track (interactive routing)", "P, T", "") {
            self.run_command("Track (interactive routing)");
        }
        if item(
            ui,
            has,
            "Differential pair",
            "P, I",
            "Route both nets of a pair together",
        ) {
            self.run_command("Differential pair routing");
        }
        if item(
            ui,
            has,
            "Via",
            "P, V",
            "Click to place vias. While routing: a via, carrying on one layer down (V; Shift+V up)",
        ) {
            self.run_command("Via");
        }
        if item(
            ui,
            has,
            "Pad or mounting hole",
            "P, P",
            "A pad of no part: a test pad, a wire's hole, a screw's hole",
        ) {
            self.set_tool(Tool::Pad);
        }
        ui.separator();
        if item(
            ui,
            has,
            "Bond wire",
            "",
            "Chip and wire: click a die's pad, then the board's (gold, 25 um; edit in Board > Edge plating, coins and enclosure…)",
        ) {
            self.set_tool(Tool::Bond);
        }
        if item(ui, has, "String (text)", "P, S", "") {
            self.set_tool(Tool::Text);
        }
        ui.add_enabled_ui(has, |ui| {
            sub(ui, "Line, arc, circle", |ui| {
                for k in crate::linetool::Kind::ALL {
                    let key = if k == crate::linetool::Kind::Line {
                        "P, L"
                    } else {
                        ""
                    };
                    let tip = "On the overlay, mechanical, mask or keep-out layers";
                    if item(ui, true, k.label(), key, tip) {
                        self.draw_line(k);
                    }
                }
            });
        });
        ui.add_enabled_ui(has, |ui| {
            sub(ui, "Dimension", |ui| {
                for k in crate::editing::DIM_KINDS {
                    let (name, key) = match k {
                        None => ("Linear, point to point", "P, D"),
                        Some(k) => (k.label(), ""),
                    };
                    if item(ui, true, name, key, "") {
                        self.draw_dim(k);
                    }
                }
            });
        });
        if item(
            ui,
            has,
            "Polygon pour, region, keepout, cutout",
            "P, G",
            "Draw and edit shapes; a pour's thermal relief style",
        ) {
            self.set_tool(Tool::Shape);
        }
        if item(
            ui,
            has,
            "Polygon Manager…",
            "",
            "Every pour: pour again, shelve, order, hatch; add a plane",
        ) {
            self.polys.open = true;
        }
        if item(
            ui,
            has,
            "Keepout region",
            "",
            "Draw on the Keep-Out layer: no copper, tracks or vias inside",
        ) {
            self.draw_shape(trace_core::shape::Kind::Keepout);
        }
        if item(
            ui,
            has,
            "Board cutout",
            "",
            "Draw a hole milled through the board",
        ) {
            self.draw_shape(trace_core::shape::Kind::BoardCutout);
        }
        if item(
            ui,
            has,
            "Board step",
            "",
            "An area where the upper or lower layers stop, so that an inner layer lies open",
        ) {
            self.go_board();
            self.mode3d = false;
            self.set_tool(Tool::Step);
        }
        ui.separator();
        if item(
            ui,
            has,
            "Component…",
            "P, C",
            "Open the footprint editor and place a footprint",
        ) {
            self.run_command("Component");
        }
        if item(ui, has, "Via stitching and fences…", "", "Fill a ground net's pours with stitching vias, or line a net's tracks with a via fence") {
            self.stitch.open = true;
        }
        if item(
            ui,
            has,
            "Test points…",
            "",
            "One probe point per net for bed-of-nails or flying-probe test",
        ) {
            self.tests.open = true;
        }
        if item(
            ui,
            has,
            "Teardrops…",
            "",
            "Teardrops where tracks meet vias and pads",
        ) {
            self.tidy.open = true;
        }
    }

    /// Puts tracks and vias on the nets of the pads they are joined to.
    fn copper_from_pads(&mut self) {
        let Some(s) = &self.scene else { return };
        let edits = trace_core::netfollow::follow(&s.board, None);
        match trace_core::netfollow::count(&edits) {
            0 => {
                let text = "Tracks and vias are on their pads' nets already.";
                self.message = Some((text.into(), false));
            }
            n => self.apply_edits(
                &format!("Put {} on their pads' nets", trace_core::netfollow::told(n)),
                edits,
            ),
        }
    }

    fn design_menu(&mut self, ui: &mut egui::Ui, has: bool) {
        let sheets = !self.schem.is_empty() && self.schem.loading().is_none();
        let what = "Carry the sheets' parts, nets and rules to the board; lists the changes first";
        if item(ui, sheets, "Update PCB from schematic…", "", what) {
            match &self.scene {
                Some(s) => {
                    self.schem.update_board(s, &self.fped.lib.footprints);
                    self.schem_told = None;
                    self.go_schematic();
                }
                None => self.new_board_window(),
            }
        }
        let what = "Tracks and vias take the net of the pads they are joined to; copper that joins pads of two nets stays as it is";
        if item(ui, has, "Update copper nets from pads", "", what) {
            self.copper_from_pads();
        }
        ui.separator();
        if item(
            ui,
            has,
            "Rules…",
            "",
            "PCB Rules and Constraints Editor: clearance, width, via style, pairs, mask, plane, fab and placement rules by category, with scopes and priorities. DRC and the router follow them",
        ) {
            self.rules_win.open_at(None);
        }
        if item(
            ui,
            has,
            "Add the usual rules",
            "",
            "A starting set, sized from the board's own copper, for every kind of rule it has none of",
        ) {
            self.add_usual_rules();
        }
        if item(
            ui,
            has,
            "Rules and constraints (Constraint Manager)…",
            "C",
            "Length, match, skew and via limits, by net, class and pair",
        ) {
            self.cm.open = true;
        }
        if item(
            ui,
            has,
            "Layer stack and impedance…",
            "I",
            "Stack-up, widths for target impedance, and each pair's impedance",
        ) {
            self.imp.open = true;
        }
        if item(
            ui,
            has,
            "Rigid-flex zones and bends…",
            "",
            "Areas with their own layers, where the flex bends, and the IPC-2223 flex checks",
        ) {
            self.flex.open = true;
        }
        if item(
            ui,
            has,
            "Edge plating, coins and enclosure…",
            "",
            "Plated board edges, copper coins through the board, and the metal box it sits in",
        ) {
            self.mech.open = true;
        }
        sub(ui, "Board Shape", |ui| {
            use trace_core::shape::Kind;
            if item(
                ui,
                has,
                "Redefine Board Shape",
                "",
                "Draw the board's edge anew: click each corner, click the first corner to close",
            ) {
                self.draw_shape(Kind::Outline);
            }
            if item(ui, has, "Edit Board Shape", "", "Drag the edge's corners; drag an edge's middle to add a corner (or click the yellow edge with Select)") {
                self.edit_board_shape();
            }
            let tracks = self.edit.sel.tracks.len() + self.edit.sel.arcs.len();
            if item(
                ui,
                has && tracks >= 3,
                "Define Board Shape from Selected Objects",
                "",
                "Select lines that close a ring (on the Keep-Out or a mechanical layer) first",
            ) {
                self.board_shape_from_sel();
            }
            ui.separator();
            if item(
                ui,
                has,
                "Define Board Cutout",
                "",
                "Draw a hole milled through the board",
            ) {
                self.draw_shape(Kind::BoardCutout);
            }
        });
        ui.separator();
        if item(
            ui,
            has,
            "Copy block layout (reuse)…",
            "",
            "Place and route another instance of a block as one already laid out",
        ) {
            self.reuse.open = true;
        }
        let sel_n = self.edit.sel.parts.len();
        if item(ui, has && sel_n > 0, "Net tie: mark selected parts", "", "Their own copper may join their nets: the rule check does not call it a short. Click again to unmark") {
            self.toggle_net_ties();
        }
        if item(
            ui,
            has,
            "Pin and gate swap…",
            "",
            "Two pins or two gates of a part trade nets; the schematic changes to match",
        ) {
            self.swap.open = true;
        }
        if item(
            ui,
            has,
            "Re-annotate by position",
            "",
            "Number each kind of part (R, C, U...) again in rows from the top of the board, left to right, top side first; the open schematic follows",
        ) {
            self.reannotate();
        }
        if item(
            ui,
            has && !self.schem.slots.is_empty(),
            "Update Schematic from PCB",
            "",
            "Carry the board's designators, values and footprints to the open schematic",
        ) {
            self.update_schematic(&Default::default());
        }
        ui.separator();
        if item(ui, has, "Backdrill long via stubs", "", "Every via whose stub is longer than its rule allows (the back drilling rule, or 10 mil on pair nets)") {
            if let Some(scene) = &self.scene {
                let edits = trace_core::backdrill::plan(&scene.board);
                if edits.is_empty() {
                    self.message = Some(("No via stub is longer than its rule allows".into(), false));
                } else {
                    let n = edits.len() / 2;
                    self.apply_edits(&format!("Backdrilled {n} vias"), edits);
                }
            }
        }
        let drilled = self.scene.as_ref().is_some_and(|s| {
            s.board
                .geometry
                .vias
                .iter()
                .any(|v| v.fab.back_top.is_some() || v.fab.back_bottom.is_some())
        });
        if item(ui, drilled, "Remove backdrills", "", "") {
            if let Some(scene) = &self.scene {
                let edits = trace_core::backdrill::clear(&scene.board);
                let n = edits.len() / 2;
                self.apply_edits(&format!("Removed {n} backdrills"), edits);
            }
        }
        ui.separator();
        if item(
            ui,
            has,
            "Make a panel…",
            "",
            "Copies of the board in a panel, with rails, tabs and mouse bites or V-score",
        ) {
            self.panel.open = true;
        }
    }

    fn tools_menu(&mut self, ui: &mut egui::Ui, has: bool) {
        if item(ui, has, "Design Rule Check…", "", "Altium's Design Rule Checker: which rules run online and in a batch run, the report, Run Design Rule Check") {
            self.drc.dialog = true;
        }
        if item(
            ui,
            has,
            "Walk through the problems",
            "F8",
            "Every violation one at a time, the worst first, zoomed to; F8 for the next",
        ) {
            self.go_board();
            self.mode3d = false;
            self.walk_step(false);
        }
        if item(
            ui,
            has,
            "Rules and Violations",
            "D",
            "The violations by rule class and rule; click one to zoom there",
        ) {
            self.drc.open = true;
        }
        if item(
            ui,
            has,
            "Reset Error Markers",
            "",
            "Clear the violations shown until the next check",
        ) {
            self.drc.reset_markers();
        }
        if item(
            ui,
            has,
            "3D clearance…",
            "",
            "Part bodies that touch or come too close, Height rules, bodies over the board edge",
        ) {
            self.clear3d.open = true;
        }
        ui.separator();
        if item(
            ui,
            has,
            "Teardrops and gloss…",
            "",
            "Teardrops; tidy routing: merge straight joins, cut dangling tracks, chamfer corners",
        ) {
            self.tidy.open = true;
        }
        if item(ui, has, "Test points…", "", "") {
            self.tests.open = true;
        }
        if item(ui, true, "Filter…", "", "Band-pass and low-pass filters from the band you give: microstrip and stripline, cavities, waveguide, helical, crystal and LC; response, dimensions, a 3D check that corrects them, HFSS script") {
            self.filter.open = true;
        }
        if item(ui, true, "Splitter and balun…", "", "A wideband Wilkinson splitter or combiner, with the power in each resistor, or a wideband balun, its outputs isolated if wanted; response, 3D check, HFSS script, board") {
            self.divider.open = true;
        }
        if item(ui, true, "Diplexer and triplexer…", "", "One common port and a microstrip filter for each of two or three bands, tuned together: response, isolation and delay, a 3D check that corrects them, board and HFSS script") {
            self.mux.open = true;
        }
        if item(ui, true, "Log-periodic antenna…", "", "Dipoles on a board for a band of an octave or ten: sizes, match, gain and beam at every frequency, a 3D check, board and HFSS script") {
            self.lpda.open = true;
        }
        if item(ui, true, "Quad-ridged horn…", "", "A horn for both polarisations over a band of up to 40 to 1: ridges, cavity and feed searched for the match, S11 and gain in 3D, HFSS script, profile for the mill") {
            self.horn.open = true;
        }
        if item(ui, true, "RF circuit…", "", "Draw a circuit of lumped parts, lines, strips and S-parameter files; S at every port as you move the sliders, goals and the search for them, and how many of those made will keep them") {
            self.rfckt.open = true;
        }
        if item(ui, true, "Impedance matching…", "", "Networks that join a source and a load over a band: every ladder of inductors, capacitors, lines and stubs tried, its way over the Smith chart, sliders to tune it, how it stands values that are off") {
            self.matching.open = true;
        }
        if item(ui, true, "Amplifier…", "", "From a transistor's S-parameters and noise: is it stable, which resistor makes it so, what gain and noise it gives from which source and load, and the matching networks on both sides, tuned together over a band") {
            self.amp.open = true;
        }
        if item(ui, true, "Load pull…", "", "From a transistor's model: power and efficiency into every load, the matching networks for the best one over a band, whether the amplifier oscillates, and what it does driven into compression") {
            self.pull.open = true;
        }
        if item(ui, true, "Via design…", "", "A via, or a pair for differential, through this board's layers: the antipad, ground vias and pitch that send back least, how near the next one may stand for the isolation you want; response, 3D view, HFSS script") {
            self.viafield.open = true;
        }
        if item(ui, true, "Eye diagram and TDR…", "", "What a cable, connector or trace known by its S-parameters (.s2p, .s4p) does to 10, 25 or 56 Gb/s data, with the best equaliser if asked, and its impedance along the way") {
            self.eyes.open = true;
        }
        sub(ui, "Connectors", |ui| {
            if item(ui, true, "Pin-field connector…", "", "Samtec's SEAM8 and SEAF8 (0.8 mm) mated between two boards: which contacts carry signals and which ground, and in 3D what a signal or a pair loses and its neighbours hear; 3D view, HFSS script") {
                self.pins.open = true;
            }
            if item(ui, true, "Right-angle backplane connector…", "", "Samtec's EBTM right-angle header (ExaMAX, four pairs a column): what a pair loses from the board to its contact and what the pairs around it hear, solved in 3D; 3D view, HFSS script") {
                self.wafers.open = true;
            }
            if item(ui, has, "Pin delays…", "", "How long a signal takes inside a part, pin by pin (a package, a right-angle connector): typed, from a file or from the connector solved. It counts when lengths are matched") {
                self.pindelay.open = true;
            }
            if item(ui, true, "Edge launch (SMA)…", "", "An edge-mount SMA on a coplanar line, solved with its connector: AI shapes the matching section to your S11 goal; E field and surface current in 3D") {
                self.launch.open = true;
            }
            if item(ui, has, "Optimise pad…", "", "A connector's signal pad: its size, the ground cut-out under it and its ground vias, solved in 3D against an S11 goal. Right-click the pad on the board to start") {
                self.padopt.open = true;
            }
        });
        if item(ui, true, "Couplers and reflectionless filter…", "", "A directional coupler over a very wide band (1 to 18 GHz), forward and reverse at once, a branch-line or ring hybrid, or a band-pass that keeps what it rejects instead of sending it back; response, 3D check, HFSS script, board") {
            self.coupler.open = true;
        }
        ui.separator();
        ui.add_enabled_ui(has, |ui| {
            sub(ui, "Signal and power integrity", |ui| {
                if item(ui, true, "Signal simulation (IBIS)…", "", "Waveforms and the eye of the selected net, driven and received by IBIS models") {
                    self.sim.open = true;
                }
                if item(ui, true, "Power integrity (IR drop)…", "", "DC voltage drop over a supply net's pours, tracks and vias") {
                    self.power.open = true;
                }
                if item(ui, true, "PDN impedance and decaps…", "", "Supply impedance from 100 kHz to 1 GHz from the planes, decaps and VRM, with a decap optimiser") {
                    self.pdn.open = true;
                }
                if item(ui, true, "Thermal (3D, heatsinks)…", "", "Steady-state temperatures: board copper and vias, JEDEC two-resistor packages, plate-fin heatsinks, natural or forced air and radiation; Tj per part and maps per layer") {
                    self.thermal.open = true;
                }
                if item(ui, true, "Bus simulation (DDR, parallel)…", "", "Every bit of a bus: its eye with the nets beside it switching, its valid window against the strobe, setup/hold margins, the receiver mask; as routed, trained and deskewed") {
                    self.bus_sim.open = true;
                }
                if item(ui, true, "EMI check…", "", "Fast nets over plane gaps and splits, layer changes with no return via, tracks near the edge, edge stitching, and each clock's radiation against the FCC or CISPR limit") {
                    self.emi.open = true;
                }
                if item(ui, true, "Via S-parameters (3D)…", "", "3D full-wave solve of a via or via pair: return and insertion loss, stub resonance, Touchstone") {
                    self.via.open = true;
                }
                if item(ui, true, "Smith chart…", "", "S11 of Touchstone files or of the last via solve on the impedance chart: Z, VSWR and return loss at markers") {
                    self.smith.open = true;
                }
                if item(ui, true, "Antenna…", "", "A patch, stacked patch, dipole or monopole from its starting dimensions, solved with the 3D FEM: S11, gain, pattern cuts, arrays, HFSS and openEMS scripts") {
                    self.antenna.open = true;
                }
                if item(ui, true, "Pair cross-sections…", "", "Track widths and gaps on a layer that give the target Zdiff, ranked by loss") {
                    self.pairs.open = true;
                }
                if item(ui, true, "Impedance check…", "", "Every controlled trace and via kind against its target impedance (pairs, coax nets, rules)") {
                    self.zcheck.open = true;
                }
                if item(ui, true, "Path loss…", "", "The routed path between two pins, traces, vias and parts cascaded: insertion and return loss to your GHz, Touchstone") {
                    self.pathloss.open = true;
                }
                if item(ui, true, "RF report…", "", "Every RF path from the coaxial connectors to the chips: insertion and return loss in the band, where each reflects and loses most") {
                    self.rf.open = true;
                }
            });
        });
        ui.separator();
        if item(ui, has || !self.fped.is_empty(), "Footprint editor", "", "") {
            self.studio.home = false;
            if !self.mode_fp {
                self.open_footprints();
            }
        }
        if item(
            ui,
            has,
            "Measure distance",
            "Ctrl+M",
            "Click two points; they snap to pads, vias and track ends",
        ) {
            self.go_board();
            self.set_tool(Tool::Measure);
        }
    }

    fn route_menu(&mut self, ui: &mut egui::Ui, has: bool) {
        if item(ui, has, "Interactive routing", "Ctrl+W", "") {
            self.run_command("Interactive routing");
        }
        if item(ui, has, "Interactive differential pair routing", "U, I", "") {
            self.run_command("Differential pair routing");
        }
        use crate::router::TuneMode;
        for (label, key, tip, mode) in [
            (
                "Interactive length tuning",
                "T",
                "Meanders on one net to the target length",
                TuneMode::Single,
            ),
            (
                "Interactive diff pair length tuning",
                "",
                "Both legs of a pair meander together to the target length",
                TuneMode::Pair,
            ),
            (
                "Interactive diff pair phase tuning",
                "",
                "Small bumps on a pair's shorter leg to remove its skew",
                TuneMode::Phase,
            ),
        ] {
            if item(ui, has, label, key, tip) {
                self.router.tune.mode = mode;
                self.set_tool(Tool::Tune);
            }
        }
        ui.separator();
        if item(
            ui,
            has,
            "Auto route…",
            "U, A",
            "Route the open connections with tracks and vias, around what is already on the board",
        ) {
            self.autoroute.open = true;
        }
        if item(
            ui,
            has,
            "Fanout…",
            "U, F",
            "Fan out BGA parts: a dogbone to a via between the balls, or a via in each pad",
        ) {
            self.fan.open = true;
        }
        if item(
            ui,
            has,
            "Gloss…",
            "",
            "Tidy routing: merge straight joins, cut dangling tracks, chamfer square corners",
        ) {
            self.tidy.open = true;
        }
        ui.separator();
        if item(
            ui,
            self.selected.is_some() && has,
            "Unroute selected net",
            "Shift+Del",
            "",
        ) {
            if let (Some(n), Some(scene)) = (self.selected, &self.scene) {
                let edits = router::unroute(&scene.board, n);
                let name = scene.board.nets[n as usize].name.clone();
                self.apply_edits(&format!("Unrouted {name}"), edits);
            }
        }
    }

    fn reports_menu(&mut self, ui: &mut egui::Ui, has: bool) {
        if item(
            ui,
            has,
            "Board information",
            "",
            "Size, layers, parts, nets, tracks and vias in the Properties panel",
        ) {
            self.edit.sel.clear();
            self.picked = None;
            self.selected = None;
            self.go_board();
            self.studio.show(crate::studio::Pane::Properties);
        }
        if item(
            ui,
            has,
            "Differential pair report…",
            "",
            "Every pair's lengths, skew and impedance, as text",
        ) {
            self.export_pairs();
        }
        if item(
            ui,
            has,
            "Bill of materials with part data…",
            "",
            "Parts by part number with lifecycle, stock and price; obsolete, out of stock and missing part numbers",
        ) {
            self.bom.open = true;
        }
        if item(ui, has, "Design rule violations", "", "") {
            self.drc.open = true;
        }
        if item(
            ui,
            has,
            "Return current",
            "R",
            "Where the return current of the net lit by Ctrl+click flows in the planes, and where a gap or a layer change sends it round",
        ) {
            self.go_board();
            self.mode3d = false;
            self.returns.on = !self.returns.on;
            // The net picked is the one lit.
            self.whole_net = self.selected;
            if self.returns.on && self.selected.is_none() {
                self.message = Some(("Ctrl+click a track to see its return current".into(), false));
            }
        }
        if item(
            ui,
            has,
            "Return current: worst places…",
            "",
            "Every place on the board where a return current leaves its track, the worst first, to step through",
        ) {
            self.returnlist.open = true;
        }
        if item(
            ui,
            has,
            "Before and after",
            "",
            "What changed since the board was opened, on the board itself: gone in red, new in green",
        ) {
            self.go_board();
            self.mode3d = false;
            self.since.on = !self.since.on;
        }
        if item(
            ui,
            has,
            "Cut across the board",
            "K",
            "The cross-section under the pointer: tracks, gaps, planes and vias in the layer stack",
        ) {
            self.go_board();
            self.mode3d = false;
            self.cut.clear();
            self.set_tool(Tool::Cut);
        }
        if item(ui, has, "Measure distance", "Ctrl+M", "") {
            self.go_board();
            self.set_tool(Tool::Measure);
        }
        ui.separator();
        if item(ui, true, "Messages panel", "", "") {
            self.studio.show(crate::studio::Pane::Messages);
        }
    }

    fn window_menu(&mut self, ui: &mut egui::Ui, has: bool) {
        if item(ui, true, "Home page", "", "") {
            self.go_home();
        }
        if item(ui, has, "Board", "", "") {
            self.go_board();
        }
        if item(ui, !self.schem.is_empty(), "Schematic", "", "") {
            self.go_schematic();
        }
        if item(ui, !self.fped.is_empty(), "Footprints", "", "") {
            self.studio.home = false;
            self.mode_fp = true;
        }
        ui.separator();
        sub(ui, "Panels", |ui| self.panels_menu(ui));
        if item(ui, true, "Reset panel layout", "", "") {
            self.studio.reset_layout();
        }
    }
}
