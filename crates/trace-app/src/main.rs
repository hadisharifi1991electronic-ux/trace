//! Trace desktop app: open Altium and Allegro boards, inspect nets, measure,
//! check pairs.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ahead;
mod airlines;
mod allegro;
mod ampwin;
mod antwin;
mod asideview;
mod autowin;
mod backwin;
mod bomwin;
mod buswin;
mod canvas;
mod clearwin;
mod cm;
mod comparewin;
mod couplerwin;
mod cutview;
mod datasheet;
mod dividerwin;
mod drc;
mod dropping;
mod dxfwin;
mod editing;
mod emiwin;
mod eyewin;
mod fabwin;
mod fanwin;
mod fieldview;
mod fieldwin;
mod filterwin;
mod flexwin;
mod fpview;
mod fpwizwin;
mod groupview;
mod guides;
mod hornwin;
mod imp;
mod itemform;
mod jobs;
mod jobwin;
mod keep;
mod labelwin;
mod launchwin;
mod libfiles;
mod linetool;
mod lpdawin;
mod mapview;
mod matchwin;
mod mbwin;
mod mechwin;
mod menus;
mod model3d;
mod modes;
mod muxwin;
mod names;
mod netcard;
mod newdoc;
mod overlay;
mod padwin;
mod pairwin;
mod panelize;
mod panes;
mod partform;
mod partwin;
mod pathwin;
mod pdnwin;
mod pindelaywin;
mod pinwin;
mod placing;
mod polywin;
mod power;
mod pullwin;
mod quick;
mod returnlist;
mod returnview;
mod reusewin;
mod review;
mod rfcktwin;
mod rfwin;
mod routecard;
mod router;
mod rulewin;
mod scene;
mod schfind;
mod schview;
mod scriptwin;
mod selact;
mod shapetool;
mod shown;
mod simwin;
mod sinceview;
mod smithwin;
mod snipwin;
mod split;
mod steptool;
mod stitchwin;
mod studio;
mod swapwin;
mod symedit;
mod symlib;
mod testwin;
mod thermwin;
mod tidywin;
mod toolbar;
mod varwin;
mod viafieldwin;
mod viawin;
mod view3d;
mod zwin;

use eframe::egui::{self, Color32, RichText, Stroke};
use scene::{Scene, Slot};
use std::path::PathBuf;
use trace_core::Side;

/// Whether the arguments ask for a command-line run (`trace-app.exe fem
/// ...`, `--help`) rather than the app opening a file.
fn is_command(args: &[String]) -> bool {
    match args.first() {
        None => false,
        Some(a) => !std::path::Path::new(a).exists() && !a.starts_with("-psn"),
    }
}

/// A windowed exe has no console: write to the one it was started from.
#[cfg(windows)]
fn attach_console() {
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(pid: u32) -> i32;
    }
    // ATTACH_PARENT_PROCESS
    unsafe {
        AttachConsole(u32::MAX);
    }
}

#[cfg(not(windows))]
fn attach_console() {}

/// The board of a KiCad project: the `.kicad_pcb` named as its
/// `.kicad_pro`, or the only one in a folder; its schematic where it has
/// no board.
fn kicad_board(p: &std::path::Path) -> Option<PathBuf> {
    if libfiles::ext(p) == "kicad_pro" {
        let board = p.with_extension("kicad_pcb");
        let sheets = p.with_extension("kicad_sch");
        return Some(if !board.exists() && sheets.exists() {
            sheets
        } else {
            board
        });
    }
    if !p.is_dir() {
        return None;
    }
    let mut v = std::fs::read_dir(p)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|q| libfiles::ext(q) == "kicad_pcb");
    v.next().filter(|_| v.next().is_none())
}

fn main() -> std::process::ExitCode {
    // Without a runtime around it, a file dialog ends the app on Linux.
    #[cfg(target_os = "linux")]
    let runtime = (tokio::runtime::Builder::new_multi_thread().worker_threads(1))
        .enable_all()
        .build()
        .ok();
    #[cfg(target_os = "linux")]
    let _inside = runtime.as_ref().map(|r| r.enter());
    let args: Vec<String> = std::env::args().skip(1).collect();
    if is_command(&args) {
        attach_console();
        return trace_cli::main();
    }
    match app_main() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn app_main() -> eframe::Result {
    let start_files: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(concat!("Trace Studio ", env!("CARGO_PKG_VERSION")))
            .with_inner_size([1400.0, 900.0])
            .with_min_inner_size([800.0, 500.0])
            .with_drag_and_drop(true)
            .with_icon(std::sync::Arc::new(egui::IconData {
                rgba: include_bytes!("../assets/icon-128.rgba").to_vec(),
                width: 128,
                height: 128,
            })),
        depth_buffer: 24,
        ..Default::default()
    };
    eframe::run_native(
        "Trace",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, start_files)))),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Select,
    Measure,
    /// The board's cross-section under the pointer.
    Cut,
    Route,
    Tune,
    Text,
    Dimension,
    /// Lines, boxes, circles and arcs off copper.
    Line,
    Shape,
    /// Areas where the upper or lower layers stop.
    Step,
    /// Single vias.
    Via,
    /// Pads of no part, and mounting holes.
    Pad,
    /// Bond wires: click the die's pad, then the board's.
    Bond,
}

/// A distance measurement: first point, and second once placed.
#[derive(Clone, Copy)]
pub struct Measure {
    pub a: [f32; 2],
    pub b: Option<[f32; 2]>,
}

pub struct App {
    scene: Option<Scene>,
    tool: Tool,
    measure: Option<Measure>,
    /// The bond tool's first end (the die's pad) and its net.
    bond_from: Option<(trace_core::Point, Option<u32>)>,
    pub router: router::Router,
    /// The track, arc or via last clicked, for Delete.
    pub picked: Option<scene::Source>,
    /// The board has edits not yet saved.
    pub dirty: bool,
    /// The Trace file the board saves to; none until it is saved as one.
    board_file: Option<PathBuf>,
    /// Closing or opening, waiting for the answer about unsaved edits.
    leaving: Option<keep::Leave>,
    /// That question has been answered for the next file opened.
    let_open: bool,
    keeper: keep::Keeper,
    /// The Move Selection by X, Y dialog's fields, while it is open.
    move_by: Option<[String; 2]>,
    /// The Rotate Selection dialog's angle, while it is open.
    rotate_by: Option<String>,
    allow_close: bool,
    title_dirty: bool,
    view: canvas::View,
    active: Slot,
    selected: Option<u32>,
    marker: Option<[f32; 2]>,
    overlays: overlay::Overlays,
    search: String,
    message: Option<(String, bool)>,
    /// The sheets' last note shown in the status bar.
    schem_told: Option<String>, // text, is_error
    recent: Vec<PathBuf>,
    show_pairs: bool,
    walk: review::Walk,
    /// What the quick bar was last shown for, and a count of the changes.
    quick_for: (trace_core::select::Sel, u64),
    pair_sort_skew: bool,
    hover: Option<String>,
    cursor: Option<[f32; 2]>,
    needs_fit: bool,
    mode3d: bool,
    steps: steptool::StepTool,
    view3d: view3d::View3d,
    /// The 3D model window for vias and cut-outs picked on the board.
    model3d: model3d::Model3dWindow,
    antenna: antwin::AntennaWindow,
    padopt: padwin::PadWindow,
    launch: launchwin::LaunchWindow,
    filter: filterwin::FilterWindow,
    divider: dividerwin::DividerWindow,
    lpda: lpdawin::LpdaWindow,
    mux: muxwin::MuxWindow,
    horn: hornwin::HornWindow,
    coupler: couplerwin::CouplerWindow,
    /// View > 3D model of an area: the next drag on the board is the box.
    box3d: bool,
    /// The last box drawn on the board (mil) and where the board's context
    /// menu was opened.
    last_box: Option<[f64; 4]>,
    menu_at: Option<[f32; 2]>,
    /// What clicks on the board pick (the Find panel).
    find: scene::Find,
    /// Etch and pins hidden per layer (the Visibility panel).
    vis: scene::Vis,
    /// The Allegro panels were put in the right dock this session.
    allegro_docked: bool,
    /// Grid dots on the board (F10 in the Allegro look).
    grid_dots: bool,
    /// The Color dialog (Ctrl+F5, `color`) is open.
    pub(crate) colors_open: bool,
    /// A stroke being drawn (Ctrl + right drag), screen points.
    pub(crate) stroke: Option<Vec<[f32; 2]>>,
    /// A finished stroke, read after the canvas is drawn.
    pub(crate) stroke_done: Option<Vec<[f32; 2]>>,
    /// Snap grid, mil (0: off): moved parts' origins, free route points
    /// and measuring land on it; the grid dots follow it.
    grid_snap: f32,
    /// Shade what is off the board (Allegro look) white.
    off_board: bool,
    /// The command line (Allegro look): what is typed, and a point it
    /// picks as if clicked there.
    cmd: allegro::Cmd,
    finder: modes::Search,
    cm: cm::Cm,
    imp: imp::Imp,
    mode_sch: bool,
    schem: schview::Schematics,
    /// The footprint editor is showing.
    mode_fp: bool,
    fped: fpview::FpEditor,
    ctx: egui::Context,
    /// Where the board view should go on its next frame: a point and zoom,
    /// or an area to fit.
    focus: Option<Focus>,
    /// Counts edits, so a re-pour started before the latest one is dropped.
    generation: u64,
    /// A re-pour running in the background, and the edit count it is for.
    repour: Option<(
        u64,
        std::sync::mpsc::Receiver<Option<trace_core::edit::Edit>>,
    )>,
    /// Single layer mode: which layers were shown before it was turned on.
    single: Option<Vec<(Slot, bool)>>,
    /// Scroll the layer tabs to the current layer on the next frame.
    scroll_tab: bool,
    pub drc: drc::Drc,
    panel: panelize::PanelWindow,
    fab: fabwin::FabWindow,
    sim: simwin::SimWindow,
    power: power::PowerWindow,
    pdn: pdnwin::PdnWindow,
    thermal: thermwin::ThermalWindow,
    bus_sim: buswin::BusWindow,
    emi: emiwin::EmiWindow,
    via: viawin::ViaWindow,
    smith: smithwin::SmithWindow,
    matching: matchwin::MatchWindow,
    rfckt: rfcktwin::RfCircuitWindow,
    amp: ampwin::AmpWindow,
    pull: pullwin::PullWindow,
    viafield: viafieldwin::ViaFieldWindow,
    pins: pinwin::PinWindow,
    wafers: backwin::BackWindow,
    eyes: eyewin::EyeWindow,
    pindelay: pindelaywin::PinDelayWindow,
    zcheck: zwin::ZWindow,
    pathloss: pathwin::PathWindow,
    rf: rfwin::RfWindow,
    compare: comparewin::CompareWindow,
    pub(crate) bom: bomwin::BomWindow,
    pub(crate) flex: flexwin::FlexWindow,
    pub(crate) mech: mechwin::MechWindow,
    pub(crate) rules_win: rulewin::RulesWindow,
    pairs: pairwin::PairWindow,
    stitch: stitchwin::StitchWindow,
    tidy: tidywin::TidyWindow,
    labels: labelwin::LabelWindow,
    drop: dropping::Dropping,
    lines: linetool::LineTool,
    array: selact::ArrayWin,
    new_docs: newdoc::NewWin,
    parts: partwin::PartWin,
    air: airlines::Airlines,
    ahead: ahead::Ahead,
    aside: asideview::AsideView,
    /// The net lit by Ctrl+click.
    whole_net: Option<u32>,
    /// What goes along with the part being moved in 3D.
    moving_with: Option<trace_core::select::Sel>,
    carrying: groupview::Carrying,
    /// Its card, and the net, board and units it was made for.
    net_card: netcard::Kept,
    /// The Cut tool's line and section.
    cut: cutview::CutView,
    since: sinceview::SinceView,
    split: split::Split,
    returns: returnview::ReturnView,
    returnlist: returnlist::ReturnList,
    map: mapview::MapView,
    /// The layer whose tab the pointer is on this frame, and since when.
    over_tab: Option<Slot>,
    peek: Option<(Slot, f64)>,
    /// The board view on its way to another place, and which board (and
    /// side) it last showed.
    glide: Option<mapview::Glide>,
    glided: Option<(PathBuf, bool)>,
    /// Asked for on the canvas, done once it is drawn.
    sel_todo: Option<selact::SelAct>,
    /// Which layers each board was left showing.
    shown: shown::Shown,
    dxf: dxfwin::DxfWin,
    /// Layers to show once the pending edits are made.
    pub show_slots: Vec<Slot>,
    tests: testwin::TestWindow,
    polys: polywin::PolyWindow,
    jobs: jobwin::JobWindow,
    script: scriptwin::ScriptWin,
    multi: mbwin::MbWindow,
    snips: snipwin::SnipWindow,
    /// Board renames not yet carried to the sheets (old -> new).
    pending_renames: std::collections::BTreeMap<String, String>,
    reuse: reusewin::ReuseWindow,
    clear3d: clearwin::ClearWindow,
    autoroute: autowin::AutoWindow,
    variants: varwin::VariantWindow,
    fan: fanwin::FanoutWindow,
    swap: swapwin::SwapWindow,
    /// The part being dragged.
    moving: Option<placing::Moving>,
    /// `TRACE_OPEN=move:REF,dx,dy,scale`: a part to pick up once the board
    /// is open, moved by (dx, dy) mil (for screenshots of the clearance halo).
    open_move: Option<(String, f64, f64, f32)>,
    /// The next board edit joins the last step (a part placed then dropped).
    join_next: bool,
    /// Layers (from 1) of a via span being added in the route bar.
    new_span: (u8, u8),
    /// The selection of many things, the clipboard, text and dimensions.
    pub edit: editing::Editing,
    /// Show the mechanical layers once the next edit is in (a dimension).
    pub show_mechanical: bool,
    /// The Shape tool: drawing and editing pours, regions and outlines.
    pub shape: shapetool::ShapeTool,
    /// Trace Studio's workspace: docks, document tabs, units, theme.
    pub studio: studio::Studio,
    pub panes: panes::PaneState,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Focus {
    Point([f32; 2], f32),
    Area([f32; 4]),
}

const RECENT_KEY: &str = "recent_files";

impl App {
    fn new(cc: &eframe::CreationContext<'_>, start_files: Vec<PathBuf>) -> Self {
        let studio =
            studio::Studio::from_store(cc.storage.and_then(|s| s.get_string(studio::STORE_KEY)));
        studio::apply_theme(&cc.egui_ctx, studio.dark);
        let recent = cc
            .storage
            .and_then(|s| s.get_string(RECENT_KEY))
            .map(|s| {
                s.lines()
                    .filter(|l| !l.is_empty())
                    .map(PathBuf::from)
                    .collect()
            })
            .unwrap_or_default();
        let mut app = App {
            scene: None,
            tool: Tool::Select,
            measure: None,
            bond_from: None,
            router: router::Router::new(),
            picked: None,
            dirty: false,
            move_by: None,
            rotate_by: None,
            allow_close: false,
            board_file: None,
            leaving: None,
            let_open: false,
            keeper: Default::default(),
            title_dirty: false,
            view: canvas::View::default(),
            active: Slot::Copper(0),
            selected: None,
            marker: None,
            overlays: overlay::Overlays::default(),
            search: String::new(),
            message: None,
            schem_told: None,
            recent,
            show_pairs: false,
            walk: review::Walk::default(),
            quick_for: Default::default(),
            pair_sort_skew: true,
            hover: None,
            cursor: None,
            needs_fit: false,
            mode3d: false,
            steps: Default::default(),
            view3d: view3d::View3d::default(),
            model3d: Default::default(),
            antenna: Default::default(),
            padopt: Default::default(),
            launch: Default::default(),
            filter: Default::default(),
            divider: Default::default(),
            lpda: Default::default(),
            mux: Default::default(),
            horn: Default::default(),
            coupler: Default::default(),
            box3d: false,
            last_box: None,
            menu_at: None,
            find: scene::Find::default(),
            grid_dots: true,
            colors_open: false,
            stroke: None,
            stroke_done: None,
            grid_snap: 0.0,
            off_board: false,
            vis: scene::Vis::default(),
            allegro_docked: false,
            cmd: allegro::Cmd::default(),
            finder: Default::default(),
            cm: cm::Cm::new(cc.storage.and_then(|s| s.get_string(cm::STORE_KEY))),
            imp: imp::Imp::new(cc.storage.and_then(|s| s.get_string(imp::STORE_KEY))),
            mode_sch: false,
            schem: schview::Schematics::with_libs(symlib::Libraries::new(
                cc.storage.and_then(|s| s.get_string(symlib::STORE_KEY)),
            )),
            mode_fp: false,
            fped: fpview::FpEditor::default(),
            ctx: cc.egui_ctx.clone(),
            focus: None,
            single: None,
            generation: 0,
            repour: None,
            scroll_tab: false,
            drc: drc::Drc::default(),
            panel: panelize::PanelWindow::default(),
            fab: fabwin::FabWindow::default(),
            sim: simwin::SimWindow::default(),
            power: power::PowerWindow::default(),
            pdn: pdnwin::PdnWindow::default(),
            thermal: thermwin::ThermalWindow::default(),
            bus_sim: buswin::BusWindow::default(),
            emi: emiwin::EmiWindow::default(),
            via: viawin::ViaWindow::default(),
            smith: smithwin::SmithWindow::default(),
            matching: Default::default(),
            rfckt: Default::default(),
            amp: Default::default(),
            pull: Default::default(),
            viafield: Default::default(),
            pins: Default::default(),
            wafers: Default::default(),
            eyes: Default::default(),
            pindelay: Default::default(),
            zcheck: zwin::ZWindow::default(),
            pathloss: pathwin::PathWindow::default(),
            rf: rfwin::RfWindow::default(),
            compare: comparewin::CompareWindow::default(),
            bom: bomwin::BomWindow::with_key(
                cc.storage
                    .and_then(|s| s.get_string(bomwin::STORE_KEY))
                    .unwrap_or_default(),
            ),
            flex: flexwin::FlexWindow::default(),
            mech: mechwin::MechWindow::default(),
            rules_win: rulewin::RulesWindow::default(),
            pairs: pairwin::PairWindow::default(),
            stitch: stitchwin::StitchWindow::default(),
            tidy: tidywin::TidyWindow::default(),
            labels: Default::default(),
            drop: Default::default(),
            lines: Default::default(),
            array: Default::default(),
            ahead: Default::default(),
            aside: Default::default(),
            whole_net: None,
            moving_with: None,
            carrying: Default::default(),
            net_card: None,
            cut: Default::default(),
            map: Default::default(),
            over_tab: None,
            since: Default::default(),
            split: Default::default(),
            returns: Default::default(),
            returnlist: Default::default(),
            peek: None,
            glide: None,
            glided: None,
            air: airlines::Airlines::new(
                cc.storage.and_then(|s| s.get_string(airlines::STORE_KEY)),
            ),
            sel_todo: None,
            new_docs: Default::default(),
            parts: Default::default(),
            shown: shown::Shown::from_store(
                cc.storage.and_then(|s| s.get_string(shown::STORE_KEY)),
            ),
            dxf: Default::default(),
            show_slots: Vec::new(),
            tests: testwin::TestWindow::default(),
            polys: polywin::PolyWindow::default(),
            jobs: jobwin::JobWindow::default(),
            script: Default::default(),
            multi: mbwin::MbWindow::default(),
            snips: snipwin::SnipWindow::default(),
            pending_renames: Default::default(),
            reuse: reusewin::ReuseWindow::default(),
            clear3d: clearwin::ClearWindow::default(),
            autoroute: autowin::AutoWindow::default(),
            variants: varwin::VariantWindow::default(),
            fan: fanwin::FanoutWindow::default(),
            swap: swapwin::SwapWindow::default(),
            moving: None,
            open_move: None,
            join_next: false,
            new_span: (1, 2),
            edit: editing::Editing::default(),
            show_mechanical: false,
            shape: shapetool::ShapeTool::default(),
            studio,
            panes: panes::PaneState::default(),
        };
        // `TRACE_LOOK=allegro` starts in the Allegro look (for screenshots).
        if std::env::var("TRACE_LOOK").is_ok_and(|v| v.eq_ignore_ascii_case("allegro")) {
            app.studio.allegro = true;
            app.studio.show(studio::Pane::Find);
        }
        app.open_many(start_files);
        // `TRACE_OPEN=rules[:kind]` opens the rules editor at start (for
        // screenshots and tests).
        if let Ok(w) = std::env::var("TRACE_OPEN") {
            if let Some(rest) = w.strip_prefix("fields:") {
                app.antenna.open_fields(rest);
            }
            if let Some(rest) = w.strip_prefix("antenna:") {
                // antenna:KIND:GHZ[:UNKNOWNS]: the Antenna window, solving.
                app.antenna.open_spec(rest);
            } else if let Some(rest) = w.strip_prefix("symedit:") {
                // symedit:<library>[|component[|tab]]
                let mut it = rest.split('|');
                let path = it.next().unwrap_or_default();
                let comp = it.next();
                if let Some(tab) = it.next() {
                    app.schem.symedit.show_tab(tab);
                }
                if let Err(e) = app
                    .schem
                    .symedit
                    .open_path(std::path::Path::new(path), comp)
                {
                    eprintln!("symbol editor: {e}");
                }
                app.schem.symedit.open = true;
            } else if let Some(rest) = w.strip_prefix("3d") {
                // 3d[:spec]: the 3D view, set as `View3d::apply_spec` reads.
                app.mode3d = true;
                app.view3d.apply_spec(rest.trim_start_matches(':'));
            } else if let Some(m) = w.strip_prefix("mode:").and_then(modes::Mode::from_key) {
                app.studio.mode = m;
            } else if let Some(q) = w.strip_prefix("search:") {
                app.open_search();
                app.finder.text = q.into();
            } else if let Some(spec) = w.strip_prefix("coupler:") {
                // coupler:coupler|filter
                app.coupler.open_spec(spec);
            } else if let Some(spec) = w.strip_prefix("amp:") {
                // amp:LO/HI/GIVE/PATH.s2p
                app.amp.open_spec(spec);
            } else if let Some(spec) = w.strip_prefix("pull:") {
                // pull:LO/HI/OHM/DRIVE/PATH.net
                app.pull.open_spec(spec);
            } else if let Some(spec) = w.strip_prefix("viadesign:") {
                // viadesign:PITCH|0/GHZ/ISO
                app.viafield.open_spec(spec);
            } else if let Some(spec) = w.strip_prefix("backplane") {
                // backplane[:go]
                app.wafers.open_spec(spec, &cc.egui_ctx);
            } else if let Some(p) = w.strip_prefix("pindelay:") {
                // pindelay:PIN=PS,... (as a connector offers them)
                let v = p.split(',').filter_map(|x| x.split_once('='));
                let v = v.filter_map(|(n, d)| Some((n.to_string(), d.parse().ok()?)));
                app.pindelay.offer(v.collect());
            } else if let Some(spec) = w.strip_prefix("eye:") {
                // eye:[RATE[,pam4]:]FILE
                app.eyes.open_spec(spec);
            } else if let Some(spec) = w.strip_prefix("pins:") {
                // pins:se|pair|whole
                app.pins.open_spec(spec, &cc.egui_ctx);
            } else if let Some(spec) = w.strip_prefix("rfcircuit:") {
                // rfcircuit:N[:go]
                app.rfckt.open_spec(spec);
            } else if let Some(spec) = w.strip_prefix("matching:") {
                // matching:[LOAD[/lumped|lines|both[/LO/HI]]]
                app.matching.open_spec(spec);
            } else if let Some(spec) = w.strip_prefix("horn:") {
                // horn:[LO/HI]
                app.horn.open_spec(spec);
            } else if let Some(spec) = w.strip_prefix("lpda:") {
                // lpda:[LO/HI]
                app.lpda.open_spec(spec);
            } else if let Some(spec) = w.strip_prefix("mux:") {
                // mux:[LO/HI,LO/HI...]
                app.mux.open_spec(spec);
            } else if let Some(spec) = w.strip_prefix("divider:") {
                // divider:splitter|balun[:LO/HI[:UNKNOWNS]]
                app.divider.open_spec(spec);
            } else if let Some(spec) = w.strip_prefix("filter:") {
                // filter:KIND[:LO/HI[:ORDER[:UNKNOWNS]]]: the Filter
                // window with that one designed.
                app.filter.open_spec(spec);
            } else if let Some(spec) = w.strip_prefix("launch:") {
                // launch:LO/HI[:BUDGET[:STEPS]]: the Edge launch window,
                // running when a band is given.
                app.launch.open_spec(spec);
            } else if let Some(spec) = w.strip_prefix("pad:") {
                // pad:REF.PAD[:LO/HI[:BUDGET]]: that pad in Optimise pad,
                // running when a band is given.
                if let Some(scene) = &app.scene {
                    app.message = Some(app.padopt.open_spec(&scene.board, spec, app.generation));
                }
            } else if let Some(net) = w.strip_prefix("via3d:") {
                // via3d:NET: the 3D model about NET's first via.
                if let Some(scene) = &app.scene {
                    let b = &scene.board;
                    let v = b
                        .nets
                        .iter()
                        .position(|n| n.name.eq_ignore_ascii_case(net))
                        .and_then(|id| {
                            b.geometry
                                .vias
                                .iter()
                                .position(|v| v.net == Some(id as u32))
                        });
                    if let Some(v) = v {
                        app.edit.sel.vias.insert(v);
                        app.message = Some(app.model3d.open_via(b, v));
                    }
                }
            } else if let Some(rest) = w.strip_prefix("thermal:") {
                // thermal:NET=AMPS[@SRC][:V];...: the thermal window solving
                // those rails' IR-drop heating.
                app.thermal.preset(rest);
            } else if let Some(rest) = w.strip_prefix("find:") {
                // find:TEXT: the schematic's Find Text, searched.
                app.schem.find.preset(rest);
            } else if let Some(rest) = w.strip_prefix("schat:") {
                // schat:x0,y0,x1,y1: the schematic showing that box (mil).
                let v: Vec<f32> = rest
                    .split(',')
                    .filter_map(|s| s.trim().parse().ok())
                    .collect();
                if let [a, b, c, d] = v[..] {
                    app.schem.focus_on([a, b, c, d]);
                }
            } else if let Some(rest) = w.strip_prefix("tune:") {
                // tune:mode,style,layer,x,y,scale[,target]: the tuning tool in that
                // mode and style on copper layer `layer` (from 0), the view
                // centred on (x, y) mil (for screenshots).
                let v: Vec<&str> = rest.split(',').map(str::trim).collect();
                if let Some(t) = v.get(6).and_then(|t| t.parse().ok()) {
                    app.router.tune.target = Some(t);
                }
                if let [mode, style, layer, x, y, s, ..] = v[..] {
                    use crate::router::TuneMode;
                    app.router.tune.mode = match mode {
                        "pair" => TuneMode::Pair,
                        "phase" => TuneMode::Phase,
                        _ => TuneMode::Single,
                    };
                    // style[/miter|arc[/angle][/size %]], e.g. accordion/arc/80
                    // or sawtooth/miter/30/100.
                    let mut it = style.split('/');
                    let sh = &mut app.router.tune.style;
                    if let Some(st) = it.next().and_then(trace_core::route::TuneStyle::parse) {
                        sh.style = st;
                    }
                    sh.round = it.next() == Some("arc");
                    let nums: Vec<f64> = it.filter_map(|x| x.parse().ok()).collect();
                    match (sh.round, &nums[..]) {
                        (true, [size, ..]) => sh.size = size / 100.0,
                        (false, [angle, size, ..]) => {
                            sh.angle = *angle;
                            sh.size = size / 100.0;
                        }
                        (false, [angle]) => sh.angle = *angle,
                        _ => {}
                    }
                    app.set_tool(Tool::Tune);
                    if let Ok(l) = layer.parse() {
                        app.active = Slot::Copper(l);
                    }
                    if let (Ok(x), Ok(y), Ok(s)) = (x.parse(), y.parse(), s.parse()) {
                        app.needs_fit = false;
                        app.focus = Some(Focus::Point([x, y], s));
                    }
                }
            } else if let Some(rest) = w.strip_prefix("step") {
                // step[:SIDE,MIL,OPEN[,3d]]: the Board step tool, with a
                // strip made along that edge down to that copper layer.
                app.set_tool(Tool::Step);
                if let Some(scene) = &app.scene {
                    if let Some((l, e)) = app.steps.open_spec(&scene.board, rest) {
                        app.mode3d = rest.ends_with(",3d");
                        app.apply_edits(&l, e);
                    }
                }
            } else if let Some(rest) = w.strip_prefix("move:") {
                let v: Vec<&str> = rest.split(',').collect();
                if let [r, dx, dy, sc] = v[..] {
                    if let (Ok(dx), Ok(dy), Ok(sc)) = (dx.parse(), dy.parse(), sc.parse()) {
                        app.open_move = Some((r.to_string(), dx, dy, sc));
                    }
                }
            } else if let Some(rest) = w.strip_prefix("at:") {
                // at:x,y,scale: the board view centred on (x, y) mil at
                // `scale` pixels per mil.
                let v: Vec<f32> = rest
                    .split(',')
                    .filter_map(|s| s.trim().parse().ok())
                    .collect();
                if let [x, y, s] = v[..] {
                    app.needs_fit = false;
                    app.focus = Some(Focus::Point([x, y], s));
                }
            } else if let Some(rest) = w.strip_prefix("drc") {
                // drc[:dialog]: the Rules and Violations panel (and the
                // checker dialog).
                app.drc.open = true;
                app.drc.dialog = rest == ":dialog";
            } else if let Some(rest) = w.strip_prefix("fpwizard") {
                // fpwizard[:family]: the footprint editor with the wizard.
                app.fped.wizard_example(rest.trim_start_matches(':'));
                app.mode_fp = true;
            } else if w == "path:eye" {
                // The Path window with its eye section open.
                app.pathloss.open = true;
                app.pathloss.show_eye = true;
            } else if let Some(p) = w.strip_prefix("script:") {
                // script:PATH[:run]: the Run Script window with that file.
                let (p, go) = match p.strip_suffix(":run") {
                    Some(q) => (q, true),
                    None => (p, false),
                };
                app.open_script(std::path::Path::new(p));
                app.script.open = true;
                if go {
                    app.run_script();
                }
            } else if let Some(r) = w.strip_prefix("moveby:") {
                // moveby:REF: the part selected and Move Selection by X, Y open.
                if let Some(i) = app
                    .scene
                    .as_ref()
                    .and_then(|s| s.board.components.iter().position(|c| c.designator == r))
                {
                    app.edit.sel.parts.insert(i);
                }
                app.move_by = Some(["100".into(), "-50".into()]);
            } else if w == "colors" {
                // The Color dialog.
                app.colors_open = true;
            } else if w == "polygons" {
                // The Polygon Manager.
                app.polys.open = true;
            } else if w == "outjob" {
                // The Output Job window.
                app.jobs.open = true;
            } else if w == "spice" {
                // The schematic's SPICE window.
                app.schem.open_spice();
            } else if let Some(rest) = w.strip_prefix("spice:power") {
                // spice:power[:STEP:STOP][:lt]: a transient run of the
                // open sheets with the power measurements.
                app.schem.open_spice_power(rest);
            } else if w == "template" {
                // The schematic's Sheet Template window.
                app.schem.open_template();
            } else if w == "params" {
                // The schematic's Parameter Manager.
                app.schem.open_params();
            } else if w == "snippets" {
                app.snips.open = true;
            } else if w == "multiboard" {
                app.multi.open = true;
            } else if w == "imp" {
                // The layer stack and impedance window.
                app.imp.open = true;
            } else if w == "mech" {
                // The edge plating, coins and enclosure window.
                app.mech.open = true;
            } else if let Some(rest) = w.strip_prefix("rules") {
                let kind = rest.strip_prefix(':').filter(|k| !k.is_empty());
                app.rules_win.open_at(kind);
                if let (Some(k), Some(scene)) = (kind, app.scene.as_ref()) {
                    app.rules_win.pick_first(&scene.board, k);
                }
            }
        }
        app
    }

    fn open(&mut self, path: PathBuf) {
        // A drawing goes onto the open board.
        if (path.extension()).is_some_and(|e| e.eq_ignore_ascii_case("dxf")) {
            self.open_dxf(&path);
            return;
        }
        // A KiCad project's folder, or its .kicad_pro, is its board.
        let path = kicad_board(&path).unwrap_or(path);
        if self.hold_open(&path) {
            return;
        }
        self.studio.home = false;
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if libfiles::has_symbols(&path) {
            match self.schem.symedit.open_path(&path, None) {
                Ok(()) => {
                    // To place from, too.
                    let _ = self.schem.libs.load(&path);
                    self.message = None;
                }
                Err(e) => {
                    self.message = Some((format!("Could not open {}: {e}", path.display()), true))
                }
            }
            return;
        }
        if libfiles::has_footprints(&path) {
            // An integrated library's symbols go to Place symbol.
            let symbols = (ext == "intlib")
                .then(|| self.schem.libs.load(&path).ok())
                .flatten()
                .and_then(|()| {
                    self.schem
                        .libs
                        .libs
                        .iter()
                        .find(|(p, _)| p == &path)
                        .map(|(_, l)| l.symbols.len())
                })
                .unwrap_or(0);
            match self.fped.open_file(&path) {
                Err(_) if symbols > 0 => {
                    self.message = Some((
                        format!(
                            "{} has no footprints; its {symbols} symbols are in Place symbol (P in a schematic)",
                            path.display()
                        ),
                        false,
                    ));
                }
                Ok(()) => {
                    self.mode_fp = true;
                    self.mode_sch = false;
                    self.mode3d = false;
                    self.message = None;
                    self.recent.retain(|p| p != &path);
                    self.recent.insert(0, path.clone());
                    self.recent.truncate(8);
                }
                Err(e) => {
                    self.message = Some((format!("Could not open {}: {e}", path.display()), true))
                }
            }
            return;
        }
        if ["schdoc", "prjpcb", "tracesch", "kicad_sch"].contains(&ext.as_str()) {
            self.mode_fp = false;
            self.schem.open_path(&path, &self.ctx);
            self.mode_sch = true;
            self.mode3d = false;
            self.message = None;
            self.recent.retain(|p| p != &path);
            self.recent.insert(0, path.clone());
            self.recent.truncate(8);
            if ext == "prjpcb" || ext == "kicad_sch" {
                if let Some(board) = schview::project_boards(&path)
                    .into_iter()
                    .find(|b| b.exists())
                {
                    self.load_board(board);
                }
            }
            return;
        }
        if self.load_board(path.clone()) {
            self.mode_sch = false;
            self.mode_fp = false;
            self.recent.retain(|p| p != &path);
            self.recent.insert(0, path.clone());
            self.recent.truncate(8);
            // Bring in the schematic of the board's project, when there is one.
            if let Some(prj) = schview::find_project(&path) {
                if self.schem.project.as_ref() != Some(&prj) {
                    self.schem.open_path(&prj, &self.ctx);
                }
            }
        }
    }

    /// Loads a board; true when it opened.
    fn load_board(&mut self, path: PathBuf) -> bool {
        // A reader bug on an odd file must not take the app down with it.
        let loaded = std::panic::catch_unwind(|| Scene::load(path.clone())).unwrap_or_else(|p| {
            let why = p
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            Err(format!("the reader failed on this file ({why})"))
        });
        match loaded {
            Ok(scene) => {
                self.take_scene(scene);
                self.message = None;
                true
            }
            Err(e) => {
                self.message = Some((format!("Could not open {}: {e}", path.display()), true));
                false
            }
        }
    }

    /// Puts a board just read in the place of the open one.
    /// Remembers which layers the open board shows, under its file's name.
    fn note_shown(&mut self) {
        let Some(scene) = &self.scene else { return };
        let path = self.board_file.as_ref().unwrap_or(&scene.path);
        match &self.single {
            Some(before) => self.shown.note(path, before.iter().copied()),
            None => {
                let now = scene.layers.iter().map(|l| (l.slot, l.visible));
                self.shown.note(path, now);
            }
        }
    }

    fn take_scene(&mut self, mut scene: Scene) {
        self.note_shown();
        self.shown.apply(&scene.path, &mut scene.layers);
        self.board_file = Some(scene.path.clone()).filter(|p| {
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(trace_core::file::EXTENSION))
        });
        self.since = Default::default();
        self.since.from(&scene.board, "it was opened");
        self.scene = Some(scene);
        self.overlays = overlay::Overlays::default();
        self.drc.reset();
        self.air.reset();
        self.moving = None;
        self.view3d.reset();
        self.load_constraints();
        self.selected = None;
        self.marker = None;
        self.measure = None;
        self.bond_from = None;
        self.active = Slot::Copper(0);
        self.single = None;
        self.needs_fit = true;
    }

    /// Selects a part on the board by designator, optionally zooming to it.
    fn select_part(&mut self, designator: &str, zoom: bool) -> bool {
        let Some(scene) = &self.scene else {
            return false;
        };
        let Some((i, c)) = (scene.board.components.iter().enumerate())
            .find(|(_, c)| c.designator.eq_ignore_ascii_case(designator))
        else {
            return false;
        };
        let p = [c.x.mil() as f32, c.y.mil() as f32];
        if zoom {
            // The whole part with some of what is round it.
            self.focus = Some(match scene.part_bounds(i as u32) {
                Some([x0, y0, x1, y1]) => {
                    let m = (0.2 * (x1 - x0).max(y1 - y0)).max(60.0);
                    Focus::Area([x0 - m, y0 - m, x1 + m, y1 + m])
                }
                None => Focus::Point(p, 3.0),
            });
            self.needs_fit = false;
        }
        // Its side's copper to the front, or a pour there may hide its pads.
        if zoom && matches!(self.active, Slot::Copper(_)) {
            let last = scene.copper_count.saturating_sub(1);
            self.active = Slot::Copper(if c.side == Side::Top { 0 } else { last });
            self.scroll_tab = true;
        }
        // In 3D the part itself is lit.
        if zoom && self.mode3d {
            self.edit.sel = Default::default();
            self.edit.sel.parts.insert(i);
            self.view3d.focus = None;
        }
        self.marker = Some(p);
        self.selected = None;
        self.message = Some((
            format!(
                "{} · {} · {}",
                c.designator,
                c.footprint,
                if c.side == Side::Top { "top" } else { "bottom" }
            ),
            false,
        ));
        true
    }

    fn open_dialog(&mut self) {
        let gerber = [
            "zip", "tgz", "gbr", "ger", "gbx", "pho", "art", "gtl", "gbl", "gto", "gbo", "gts",
            "gbs", "gtp", "gbp", "gko", "gm1", "g1", "g2", "g3", "g4", "drl", "xln", "txt",
        ];
        let mut boards: Vec<&str> = vec![
            "PcbDoc",
            "pcbdoc",
            "brd",
            "BRD",
            "tracepcb",
            "kicad_pcb",
            "kicad_sch",
            "SchDoc",
            "schdoc",
            "PrjPcb",
            "prjpcb",
            "tracesch",
            "SchLib",
            "schlib",
            "kicad_sym",
        ];
        boards.extend(libfiles::FOOTPRINTS);
        boards.extend(gerber);
        if let Some(picked) = rfd::FileDialog::new()
            .add_filter("Boards, schematics and fabrication data", &boards)
            .add_filter("Altium project", &["PrjPcb", "prjpcb"])
            .add_filter("Altium PCB", &["PcbDoc", "pcbdoc"])
            .add_filter("Altium schematic", &["SchDoc", "schdoc"])
            .add_filter("Trace schematic", &["tracesch"])
            .add_filter("Footprint library", &libfiles::FOOTPRINTS)
            .add_filter("KiCad board or schematic", &["kicad_pcb", "kicad_sch"])
            .add_filter("KiCad symbols and footprints", &["kicad_sym", "kicad_mod"])
            .add_filter("Allegro board", &["brd", "BRD"])
            .add_filter("Gerber, drill or ODB++", &gerber)
            .add_filter("All files", &["*"])
            .set_title("Open a board (pick several Gerber files to load them together)")
            .pick_files()
        {
            self.open_many(picked);
        }
    }

    fn open_folder_dialog(&mut self) {
        if let Some(p) = rfd::FileDialog::new()
            .set_title("Open a folder of Gerber and drill files, or an ODB++ folder")
            .pick_folder()
        {
            self.open(p);
        }
    }

    /// Opens what was picked or dropped. Several Gerber and drill files are
    /// read together as one board; several design files (a whole project
    /// folder selected, say) open as their project: the .PrjPcb if one was
    /// picked or lists them, else the board, else the first sheet.
    fn open_many(&mut self, mut paths: Vec<PathBuf>) {
        if paths.len() <= 1 {
            if let Some(p) = paths.pop() {
                self.open(p);
            }
            return;
        }
        let is_dxf = |p: &PathBuf| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dxf"));
        if let Some(i) = paths.iter().position(is_dxf) {
            // The board first, then the drawing for it.
            let drawing = paths.remove(i);
            paths.retain(|p| !is_dxf(p));
            self.open_many(paths);
            self.open_dxf(&drawing);
            return;
        }
        let ext = |p: &PathBuf| {
            p.extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default()
        };
        let design = [
            "prjpcb",
            "pcbdoc",
            "schdoc",
            "tracesch",
            "tracepcb",
            "brd",
            "pcblib",
            "intlib",
            "tracelib",
            "schlib",
            "kicad_pcb",
            "kicad_sch",
            "kicad_mod",
            "kicad_sym",
        ];
        if !paths.iter().any(|p| design.contains(&ext(p).as_str())) {
            self.open_files(paths);
            return;
        }
        let find = |kinds: &[&str]| {
            paths
                .iter()
                .find(|p| kinds.contains(&ext(p).as_str()))
                .cloned()
        };
        let pick = find(&["prjpcb"])
            .or_else(|| {
                paths
                    .iter()
                    .filter(|p| matches!(ext(p).as_str(), "pcbdoc" | "schdoc"))
                    .find_map(|p| schview::find_project(p))
            })
            .or_else(|| find(&["tracesch"]))
            .or_else(|| find(&["pcbdoc", "tracepcb", "brd", "kicad_pcb"]))
            .or_else(|| find(&["schdoc", "kicad_sch"]))
            .or_else(|| find(&["pcblib", "intlib", "tracelib", "kicad_mod"]))
            .or_else(|| find(&["schlib", "kicad_sym"]));
        // Trace sheets and a board given together: both open, the sheets
        // first, so Update PCB has the pair.
        if let (Some(sch), Some(board)) = (
            find(&["tracesch"]),
            find(&["pcbdoc", "tracepcb", "brd", "kicad_pcb"]),
        ) {
            if pick.as_ref() == Some(&sch) {
                self.open(sch);
                self.open(board);
                return;
            }
        }
        match pick {
            Some(p) => self.open(p),
            None => {
                self.message = Some((
                    "Pick one design file (.PrjPcb opens the whole project)".into(),
                    true,
                ))
            }
        }
    }

    fn open_files(&mut self, paths: Vec<PathBuf>) {
        if self.dirty && !std::mem::take(&mut self.let_open) {
            self.leaving = Some(keep::Leave::Files(paths));
            return;
        }
        match Scene::load_files(paths) {
            Ok(scene) => {
                self.take_scene(scene);
                self.message = None;
            }
            Err(e) => self.message = Some((format!("Could not open these files: {e}"), true)),
        }
    }

    /// Makes a panel of the board and opens it in its place, unsaved.
    fn make_panel(&mut self, spec: &trace_core::panel::PanelSpec) {
        let Some(scene) = &self.scene else { return };
        if self.dirty {
            self.message = Some((
                "Save the board first: the panel opens in its place".into(),
                true,
            ));
            return;
        }
        match trace_core::panel::panelize(&scene.board, spec) {
            Ok((board, made)) => {
                let stem = scene
                    .path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "board".into());
                let path = scene
                    .path
                    .with_file_name(format!("{stem}-panel.{}", trace_core::file::EXTENSION));
                self.take_scene(Scene::from_board(path, board));
                self.board_file = None;
                self.dirty = true;
                self.title_dirty = true;
                self.message = Some((
                    format!(
                        "Panel {} × {}, {:.1} × {:.1} mm: {} tabs, {} mouse bite holes{}. Ctrl+S saves it.",
                        spec.cols,
                        spec.rows,
                        made.size[0] * 0.0254,
                        made.size[1] * 0.0254,
                        made.tabs,
                        made.bites,
                        made.vscore_layer
                            .map(|m| format!(", V-score lines on mechanical layer {m}"))
                            .unwrap_or_default()
                    ),
                    false,
                ));
            }
            Err(e) => self.message = Some((format!("Could not panelize: {e}"), true)),
        }
    }

    fn save_kicad(&mut self) {
        let Some(scene) = &self.scene else { return };
        let stem = scene
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "board".into());
        let Some(path) = rfd::FileDialog::new()
            .add_filter("KiCad board", &["kicad_pcb"])
            .set_file_name(format!("{stem}.kicad_pcb"))
            .save_file()
        else {
            return;
        };
        let text = trace_export::to_kicad(&scene.board);
        self.message = Some(match std::fs::write(&path, text) {
            Ok(()) => (
                format!("Saved {} (opens in KiCad 7 or later)", path.display()),
                false,
            ),
            Err(e) => (format!("Could not save: {e}"), true),
        });
    }

    fn save_altium(&mut self) {
        let Some(scene) = &self.scene else { return };
        let stem = scene
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "board".into());
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Altium board", &["PcbDoc"])
            .set_file_name(format!("{stem}.PcbDoc"))
            .save_file()
        else {
            return;
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        // A board opened from a binary PcbDoc is saved over that file's
        // records, so everything Trace does not edit (rules, pour settings,
        // dimensions, 3D bodies, unions...) is kept.
        let original = scene.path.clone();
        let over = original
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pcbdoc"))
            && std::fs::read(&original)
                .map(|d| d.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]))
                .unwrap_or(false);
        let result: Result<String, String> = (|| {
            let (bytes, report) = if over {
                trace_export::to_altium_over(&original, &scene.board, &name)
                    .map(|(b, r)| (b, Some(r)))
                    .map_err(|e| e.to_string())?
            } else {
                (
                    trace_export::to_altium(&scene.board, &name).map_err(|e| e.to_string())?,
                    None,
                )
            };
            // Replacing a file keeps the one there as .bak, the first time.
            if path.exists() {
                let mut bak = path.as_os_str().to_owned();
                bak.push(".bak");
                let bak = std::path::PathBuf::from(bak);
                if !bak.exists() {
                    std::fs::copy(&path, &bak).map_err(|e| format!("{}: {e}", bak.display()))?;
                }
            }
            std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
            // Read it back: the file must hold the board as saved.
            let back = trace_altium::read_pcbdoc(&path).map_err(|e| e.to_string())?;
            let diff = trace_export::altium_rt::compare(&scene.board, &back);
            let mut msg = format!("Saved {}", path.display());
            if let Some(r) = report {
                msg.push_str(&format!(" over the original board ({})", r.summary()));
            }
            if !diff.is_empty() {
                msg.push_str(&format!(". Read back differs: {}", diff.join("; ")));
            }
            Ok(msg)
        })();
        self.message = Some(match result {
            Ok(m) => {
                let bad = m.contains("Read back differs");
                (m, bad)
            }
            Err(e) => (format!("Could not save: {e}"), true),
        });
    }

    /// The board as one ODB++ job, packed as .tgz.
    fn export_odb(&mut self) {
        let Some(scene) = &self.scene else { return };
        let stem = scene
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "board".into());
        let Some(path) = rfd::FileDialog::new()
            .add_filter("ODB++ job", &["tgz"])
            .set_file_name(format!("{stem}-odb.tgz"))
            .save_file()
        else {
            return;
        };
        let opt = trace_export::FabOptions::from_board(&scene.board);
        let files = trace_export::odb_files(&scene.board, &stem, &opt);
        let result = trace_export::odb_tgz(&files).and_then(|z| std::fs::write(&path, z));
        self.message = Some(match result {
            Ok(()) => (
                format!(
                    "Saved the ODB++ job to {} ({} layers, {} parts, {} nets)",
                    path.display(),
                    files
                        .iter()
                        .filter(|f| f.name.contains("/layers/") && f.name.ends_with("/features"))
                        .count(),
                    scene.board.components.len(),
                    scene.board.nets.len()
                ),
                false,
            ),
            Err(e) => (format!("Could not save: {e}"), true),
        });
    }

    /// Top and bottom assembly views and the parts list, as a PDF.
    fn export_assembly(&mut self) {
        let Some(scene) = &self.scene else { return };
        let stem = scene
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "board".into());
        let Some(path) = rfd::FileDialog::new()
            .add_filter("PDF", &["pdf"])
            .set_file_name(format!("{stem}-assembly.pdf"))
            .save_file()
        else {
            return;
        };
        let pdf = trace_export::assembly_pdf(&scene.board, &stem, trace_export::Paper::A3);
        self.message = Some(match std::fs::write(&path, pdf) {
            Ok(()) => (
                format!(
                    "Saved the assembly drawing to {} ({} parts)",
                    path.display(),
                    scene.board.components.len()
                ),
                false,
            ),
            Err(e) => (format!("Could not save: {e}"), true),
        });
    }

    /// Makes a union of the selected parts, or breaks the unions they are
    /// in.
    fn union_sel(&mut self, make: bool) {
        let Some(scene) = self.scene.as_ref() else {
            return;
        };
        let b = &scene.board;
        let before = b.unions.clone();
        if make {
            match trace_core::union::make(b, &self.edit.sel, "") {
                Ok(u) => {
                    let name = u.last().map(|u| u.name.clone()).unwrap_or_default();
                    self.apply_edits(
                        &format!("Made union {name}"),
                        vec![trace_core::edit::Edit::Unions { before, after: u }],
                    );
                    self.message = Some((
                        format!("{name}: its parts now move together (pressing any of them drags the whole union). Ctrl+Z undoes it."),
                        false,
                    ));
                }
                Err(e) => self.message = Some((e, true)),
            }
        } else {
            let parts: Vec<String> = self
                .edit
                .sel
                .parts
                .iter()
                .filter_map(|&i| b.components.get(i).map(|c| c.designator.clone()))
                .collect();
            let gone: Vec<String> = b
                .unions
                .iter()
                .filter(|u| u.parts.iter().any(|p| parts.contains(p)))
                .map(|u| u.name.clone())
                .collect();
            if gone.is_empty() {
                self.message = Some(("None of the selected parts is in a union.".into(), false));
            } else {
                let mut after = before.clone();
                after.retain(|u| !gone.contains(&u.name));
                self.apply_edits(
                    &format!("Broke {}", gone.join(", ")),
                    vec![trace_core::edit::Edit::Unions { before, after }],
                );
            }
        }
    }

    /// Positional re-annotation of the board; the open sheets follow.
    fn reannotate(&mut self) {
        let Some(scene) = &self.scene else { return };
        let goal = trace_core::backannot::Positional::default();
        let renames = trace_core::backannot::positional(&scene.board, &goal);
        let Some(e) = trace_core::backannot::rename_board(&scene.board, &renames) else {
            self.message = Some(("Every part is already numbered by position.".into(), false));
            return;
        };
        let mut edits = vec![e];
        let before = scene.board.unions.clone();
        let after = trace_core::union::renamed(&before, &renames);
        if after != before {
            edits.push(trace_core::edit::Edit::Unions { before, after });
        }
        self.apply_edits("Re-annotate by position", edits);
        if let Some(scene) = self.scene.as_mut() {
            trace_core::variant::rename(&mut scene.board, &renames);
        }
        let n = renames.len();
        if self.schem.slots.is_empty() {
            self.message = Some((
                format!("{n} parts renumbered; no schematic is open, so open it and use Update Schematic from PCB"),
                false,
            ));
            self.pending_renames.extend(renames);
        } else {
            self.update_schematic(&renames);
            if let Some((m, bad)) = self.message.take() {
                self.message = Some((format!("{n} parts renumbered; {m}"), bad));
            }
        }
    }

    /// Update Schematic from PCB: `renames` made on the board (with any
    /// still waiting for the sheets), then values and footprints.
    fn update_schematic(&mut self, renames: &std::collections::BTreeMap<String, String>) {
        let Some(scene) = &self.scene else { return };
        let mut all = std::mem::take(&mut self.pending_renames);
        // Chains (R3 -> R2 earlier, R2 -> R1 now) end where the last one does.
        for (from, to) in renames {
            let first = all
                .iter()
                .find(|(_, v)| *v == from)
                .map(|(k, _)| k.clone())
                .unwrap_or_else(|| from.clone());
            all.insert(first, to.clone());
        }
        all.retain(|k, v| k != v);
        let changes = {
            let sheets = self.schem.open_sheets();
            trace_core::backannot::changes(&scene.board, &sheets, &all)
        };
        if changes.is_empty() {
            self.message = Some(("The schematic already matches the board.".into(), false));
            return;
        }
        let n = self.schem.back_annotate(&changes);
        let renamed = changes
            .iter()
            .filter(|c| matches!(c, trace_core::backannot::BackChange::Rename { .. }))
            .count();
        self.message = Some((
            format!(
                "Schematic updated: {renamed} parts renamed, {} values and footprints ({n} changes on the sheets)",
                changes.len() - renamed
            ),
            false,
        ));
    }

    /// Runs an Output Job into its folder beside the board file.
    fn run_output_job(&mut self, job: &trace_core::outjob::OutputJob) {
        let Some(scene) = &self.scene else { return };
        let b = &scene.board;
        let stem = scene
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "board".into());
        let dir = scene
            .path
            .parent()
            .unwrap_or(std::path::Path::new("."))
            .join(&job.folder);
        let wants = job.outputs.iter().any(|o| {
            o.enabled
                && matches!(
                    o.kind,
                    trace_core::outjob::OutputKind::Step { models: true, .. }
                )
        });
        let meshed: Vec<Option<std::sync::Arc<trace_step::Mesh>>> =
            if !wants || b.geometry.models.is_empty() {
                Vec::new()
            } else {
                match self.view3d.meshes(&b.geometry.models) {
                    Ok(m) => m.to_vec(),
                    Err(_) => trace_step::mesh_all(
                        b.geometry.models.iter().map(|m| m.step.clone()).collect(),
                    )
                    .into_iter()
                    .map(|m| m.map(std::sync::Arc::new))
                    .collect(),
                }
            };
        let refs: Vec<Option<trace_export::PartModel>> = meshed
            .iter()
            .map(|m| {
                m.as_ref().map(|m| trace_export::PartModel {
                    positions: &m.positions,
                    indices: &m.indices,
                    colors: &m.colors,
                })
            })
            .collect();
        let run = trace_export::run_job(job, b, &stem, &refs);
        let mut lines: Vec<(String, bool)> = run
            .lines
            .iter()
            .map(|l| match &l.error {
                Some(e) => (format!("{}: {e}", l.label), true),
                None => (
                    format!(
                        "{}: {} files, {} KB",
                        l.label,
                        l.files,
                        l.bytes.div_ceil(1024)
                    ),
                    false,
                ),
            })
            .collect();
        let msg = match trace_export::write_job(&run, &dir) {
            Ok(()) => (
                format!("{}: {} into {}", job.name, run.summary(), dir.display()),
                false,
            ),
            Err(e) => (format!("Could not write into {}: {e}", dir.display()), true),
        };
        lines.push(msg.clone());
        self.jobs.last = lines;
        self.message = Some(msg);
    }

    /// One of the single-file board exports: fabrication drawing, IPC-2581,
    /// STEP or DXF.
    fn export_file(&mut self, kind: ExportKind) {
        let Some(scene) = &self.scene else { return };
        let stem = scene
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "board".into());
        let (filter, ext, suffix) = match kind {
            ExportKind::FabDrawing => ("PDF", "pdf", "-fab"),
            ExportKind::Ipc2581 => ("IPC-2581", "xml", ""),
            ExportKind::Step => ("STEP", "step", ""),
            ExportKind::Dxf => ("DXF", "dxf", ""),
        };
        let Some(path) = rfd::FileDialog::new()
            .add_filter(filter, &[ext])
            .set_file_name(format!("{stem}{suffix}.{ext}"))
            .save_file()
        else {
            return;
        };
        let b = &scene.board;
        let made: Result<(Vec<u8>, String), String> = match kind {
            ExportKind::FabDrawing => {
                let holes = trace_export::fabdraw::drill_table(b);
                Ok((
                    trace_export::fab_drawing_pdf(b, &stem, trace_export::Paper::A3),
                    format!(
                        "the fabrication drawing ({} holes in {} sizes)",
                        holes.iter().map(|d| d.count).sum::<usize>(),
                        holes.len()
                    ),
                ))
            }
            ExportKind::Ipc2581 => {
                let (t, n) = trace_export::to_ipc2581(b, &stem);
                Ok((t.into_bytes(), format!("IPC-2581 ({n} features)")))
            }
            ExportKind::Step => {
                // The parts' own models: as the 3D view read them, else
                // read now.
                let meshed: Vec<Option<std::sync::Arc<trace_step::Mesh>>> =
                    match self.view3d.meshes(&b.geometry.models) {
                        Ok(m) => m.to_vec(),
                        Err(_) => trace_step::mesh_all(
                            b.geometry.models.iter().map(|m| m.step.clone()).collect(),
                        )
                        .into_iter()
                        .map(|m| m.map(std::sync::Arc::new))
                        .collect(),
                    };
                let refs: Vec<Option<trace_export::PartModel>> = meshed
                    .iter()
                    .map(|m| {
                        m.as_ref().map(|m| trace_export::PartModel {
                            positions: &m.positions,
                            indices: &m.indices,
                            colors: &m.colors,
                        })
                    })
                    .collect();
                trace_export::to_step_with(b, &stem, &Default::default(), &refs).map(|(t, r)| {
                    (
                        t.into_bytes(),
                        format!(
                            "the STEP model ({} holes, {} parts{}{}{})",
                            r.holes,
                            r.parts,
                            if r.plated > 0 {
                                format!(", {} plated edges", r.plated)
                            } else {
                                String::new()
                            },
                            if r.bonds > 0 {
                                format!(", {} bond wires", r.bonds)
                            } else {
                                String::new()
                            },
                            if r.skipped > 0 {
                                format!(
                                    "; {} holes crossing an edge or another hole left out",
                                    r.skipped
                                )
                            } else {
                                String::new()
                            }
                        ),
                    )
                })
            }
            ExportKind::Dxf => {
                let (t, n) = trace_export::to_dxf(b);
                Ok((t.into_bytes(), format!("the DXF ({n} objects)")))
            }
        };
        self.message = Some(match made {
            Ok((bytes, what)) => match std::fs::write(&path, bytes) {
                Ok(()) => (format!("Saved {what} to {}", path.display()), false),
                Err(e) => (format!("Could not save: {e}"), true),
            },
            Err(e) => (format!("Could not export: {e}"), true),
        });
    }

    fn export_pairs(&mut self) {
        let Some(scene) = &self.scene else { return };
        let Some(path) = rfd::FileDialog::new()
            .add_filter("CSV", &["csv"])
            .set_file_name("pairs.csv")
            .save_file()
        else {
            return;
        };
        let mut out =
            String::from("pair,positive,negative,p_mil,n_mil,skew_mil,p_vias,n_vias,status\n");
        for r in pair_rows(scene) {
            out += &format!(
                "{},{},{},{:.1},{:.1},{:.1},{},{},{}\n",
                r.name,
                r.pos,
                r.neg,
                r.p_len,
                r.n_len,
                r.skew,
                r.p_vias,
                r.n_vias,
                r.status.label()
            );
        }
        self.message = Some(match std::fs::write(&path, out) {
            Ok(()) => (format!("Saved {}", path.display()), false),
            Err(e) => (format!("Could not save: {e}"), true),
        });
    }

    fn find(&mut self) {
        let Some(scene) = &self.scene else { return };
        let q = self.search.trim();
        if q.is_empty() {
            return;
        }
        if let Some(c) = scene
            .board
            .components
            .iter()
            .find(|c| c.designator.eq_ignore_ascii_case(q))
        {
            let p = [c.x.mil() as f32, c.y.mil() as f32];
            self.view.center_on(p, 3.0);
            self.marker = Some(p);
            self.selected = None;
            self.message = Some((
                format!(
                    "{} · {} · {}",
                    c.designator,
                    c.footprint,
                    if c.side == Side::Top { "top" } else { "bottom" }
                ),
                false,
            ));
            return;
        }
        let up = q.to_ascii_uppercase();
        let net = scene.net_by_name.get(q).copied().or_else(|| {
            let names = &scene.board.nets;
            names
                .iter()
                .position(|n| n.name.to_ascii_uppercase() == up)
                .or_else(|| {
                    names
                        .iter()
                        .position(|n| n.name.to_ascii_uppercase().contains(&up))
                })
                .map(|i| i as u32)
        });
        match net {
            Some(n) => self.select_net(n, true),
            None => self.message = Some((format!("Nothing called \u{201c}{q}\u{201d}."), true)),
        }
    }

    fn find_in_schematic(&mut self) {
        let q = self.search.trim().to_string();
        if q.is_empty() {
            return;
        }
        if self.schem.reveal_part(&q) {
            self.select_part(&q, true);
            return;
        }
        let net = self.scene.as_ref().and_then(|scene| {
            scene.net_by_name.get(&q).copied().or_else(|| {
                scene
                    .board
                    .nets
                    .iter()
                    .position(|n| n.name.eq_ignore_ascii_case(&q))
                    .map(|i| i as u32)
            })
        });
        if let (Some(n), Some(scene)) = (net, self.scene.as_ref()) {
            if self.schem.reveal(n, scene) {
                self.selected = Some(n);
                self.marker = None;
                self.message = None;
                return;
            }
        }
        self.message = Some((
            format!("Nothing called \u{201c}{q}\u{201d} on the sheets."),
            true,
        ));
    }

    fn load_constraints(&mut self) {
        if let Some(s) = &self.scene {
            self.cm.load(s.path.display().to_string(), &s.board);
            self.imp.load(s.path.display().to_string(), &s.board);
            self.router.load(&s.board);
        }
        self.dirty = false;
        self.picked = None;
        self.edit.sel.clear();
        self.edit.dim.clear();
        self.shape.picked = None;
        self.shape.reset();
    }

    /// Applies edits as one undoable step and refreshes everything derived
    /// from the board.
    pub fn apply_edits(&mut self, label: &str, edits: Vec<trace_core::edit::Edit>) {
        let Some(scene) = self.scene.as_mut() else {
            return;
        };
        if edits.is_empty() {
            return;
        }
        // Nothing moves a locked part.
        let held = edits.iter().find_map(|e| match e {
            trace_core::edit::Edit::PlaceComponent { index, .. } => {
                scene.board.components.get(*index).filter(|c| c.locked)
            }
            _ => None,
        });
        if let Some(c) = held {
            self.message = Some((
                format!("{} is locked. Right-click it to unlock.", c.designator),
                true,
            ));
            return;
        }
        // Pours are poured again in the background from a copy of the
        // board; the result joins this step of the history when it comes.
        let mut models = std::mem::take(&mut scene.board.geometry.models);
        let before = scene.board.clone();
        std::mem::swap(&mut scene.board.geometry.models, &mut models);
        self.router
            .history
            .apply(&mut scene.board, label, edits.clone());
        self.after_edit();
        self.message = Some((format!("{label}. Ctrl+Z undoes it."), false));
        let mut copy = before;
        trace_core::edit::apply_all(&mut copy, &edits);
        let generation = self.generation;
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let result = trace_core::pour::repour_after(&copy, &edits);
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.repour = Some((generation, rx));
    }

    /// Takes in pours poured again in the background, if they are ready and
    /// the board has not changed since.
    fn poll_repour(&mut self) {
        let Some((generation, rx)) = &self.repour else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(r) => r,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(_) => None,
        };
        let generation = *generation;
        self.repour = None;
        let (Some(edit), true) = (result, generation == self.generation) else {
            return;
        };
        let Some(scene) = self.scene.as_mut() else {
            return;
        };
        let place =
            (self.shape.picked).and_then(|r| trace_core::shape::area_place(&scene.board, r));
        self.router.history.append(&mut scene.board, edit);
        if let Some(n) = place {
            self.shape.picked = trace_core::shape::nth_area(&scene.board, n);
        }
        scene.rebuild();
        self.drc.invalidate();
        self.router.board_changed();
        self.cm.board_changed();
        self.imp.board_changed();
        if let Some((text, false)) = &mut self.message {
            if !text.contains("pours") {
                *text = text.replace(". Ctrl+Z", ", pours poured again. Ctrl+Z");
            }
        }
    }

    fn after_edit(&mut self) {
        if let Some(scene) = self.scene.as_mut() {
            trace_core::connectivity::analyse(&mut scene.board);
            scene.rebuild();
            self.edit.sel.keep_valid(&scene.board);
            self.shape.keep_valid(&scene.board);
        }
        self.router.board_changed();
        self.cm.board_changed();
        self.imp.board_changed();
        self.picked = None;
        self.dirty = true;
        self.generation += 1;
    }

    fn undo(&mut self) {
        let Some(scene) = self.scene.as_mut() else {
            return;
        };
        if let Some(l) = self.router.history.undo(&mut scene.board) {
            self.after_edit();
            self.message = Some((format!("Undid: {l}"), false));
        }
    }

    fn redo(&mut self) {
        let Some(scene) = self.scene.as_mut() else {
            return;
        };
        if let Some(l) = self.router.history.redo(&mut scene.board) {
            self.after_edit();
            self.message = Some((format!("Redid: {l}"), false));
        }
    }

    /// Next visible copper layer after (or before) the given one.
    fn next_copper(&self, from: u8, up: bool) -> Option<u8> {
        let scene = self.scene.as_ref()?;
        let n = scene.copper_count as i32;
        (1..n)
            .map(|k| {
                let i = from as i32 + if up { -k } else { k };
                i.rem_euclid(n) as u8
            })
            .find(|&i| self.single.is_some() || scene.layer_visible(Slot::Copper(i)))
    }

    /// Next copper layer after (or before) the given one, shown or not.
    fn next_copper_any(&self, from: u8, up: bool) -> Option<u8> {
        let n = self.scene.as_ref()?.copper_count as i32;
        (n > 1).then(|| (from as i32 + if up { -1 } else { 1 }).rem_euclid(n) as u8)
    }

    fn delete_picked(&mut self) {
        let Some(scene) = self.scene.as_ref() else {
            return;
        };
        let g = &scene.board.geometry;
        let edit = match self.picked {
            Some(scene::Source::Track(i)) => {
                g.tracks
                    .get(i)
                    .map(|t| trace_core::edit::Edit::RemoveTrack {
                        index: i,
                        track: t.clone(),
                    })
            }
            Some(scene::Source::Arc(i)) => {
                g.arcs.get(i).map(|a| trace_core::edit::Edit::RemoveArc {
                    index: i,
                    arc: a.clone(),
                })
            }
            Some(scene::Source::Via(i)) => {
                g.vias.get(i).map(|v| trace_core::edit::Edit::RemoveVia {
                    index: i,
                    via: v.clone(),
                })
            }
            _ => None,
        };
        match edit {
            Some(e) => {
                let what = match e {
                    trace_core::edit::Edit::RemoveVia { .. } => "Deleted a via",
                    trace_core::edit::Edit::RemoveArc { .. } => "Deleted an arc",
                    _ => "Deleted a track segment",
                };
                self.apply_edits(what, vec![e])
            }
            None => {
                self.message = Some((
                    "Click a track, arc or via first, then press Delete.".into(),
                    false,
                ))
            }
        }
    }

    /// Adds the shape drawn so far, closed (Enter, double-click).
    fn finish_shape(&mut self) {
        if let Some(ring) = self.shape.finish() {
            self.add_shape(ring);
        }
    }

    /// Puts a drawn shape on the board and picks it.
    /// Pin or gate swap from the swap window: the board, then the sheets.
    fn do_swap(&mut self, act: swapwin::SwapAct) {
        use trace_core::swap::swap_pads;
        let Some(scene) = &self.scene else { return };
        let board = &scene.board;
        match &act {
            swapwin::SwapAct::Groups(part, text) => {
                let des = board.components[*part].designator.clone();
                let g = trace_core::swap::parse_groups(text);
                if let Some(e) = trace_core::swap::set_groups(board, *part, &g) {
                    self.apply_edits(&format!("Pin swap groups of {des}"), vec![e]);
                    self.message = Some((format!("{des}: {} swap groups", g.len()), false));
                }
                return;
            }
            swapwin::SwapAct::Optimise(part) => {
                let des = board.components[*part].designator.clone();
                match trace_core::swap::optimise(board, *part) {
                    Ok(o) if o.swaps.is_empty() => {
                        self.message = Some((
                            format!("{des}: no swap within its groups shortens the ratsnest"),
                            false,
                        ))
                    }
                    Ok(o) => {
                        let mut msg = format!(
                            "{des}: {} pin swaps, ratsnest {:.1} -> {:.1} mm",
                            o.swaps.len(),
                            o.before,
                            o.after
                        );
                        self.apply_edits(&format!("Optimise the pins of {des}"), o.edits);
                        if self.schem.slots.is_empty() {
                            msg.push_str(
                                "; no schematic is open, so the sheets still have the old pins",
                            );
                        } else {
                            let mut n = 0;
                            for pair in &o.swaps {
                                n += self.schem.swap_numbers(&des, std::slice::from_ref(pair));
                            }
                            if n > 0 {
                                msg.push_str("; the sheets were changed to match");
                            }
                        }
                        self.message = Some((msg, false));
                    }
                    Err(e) => self.message = Some((e, true)),
                }
                return;
            }
            _ => {}
        }
        let sheets_open = !self.schem.slots.is_empty();
        let result = match &act {
            swapwin::SwapAct::Pins(part, a, b) => {
                let des = board.components[*part].designator.clone();
                swap_pads(board, &[((*part, a.clone()), (*part, b.clone()))]).map(|s| {
                    let label = format!("Swap pins {a} and {b} of {des}");
                    (s, label, des, vec![(a.clone(), b.clone())])
                })
            }
            swapwin::SwapAct::Groups(..) | swapwin::SwapAct::Optimise(..) => return,
            swapwin::SwapAct::Gates(ga, gb) => {
                self.schem.gate_pads(board, *ga, *gb).and_then(|pairs| {
                    let des = board.components[pairs[0].0 .0].designator.clone();
                    let nums = pairs
                        .iter()
                        .map(|(x, y)| (x.1.clone(), y.1.clone()))
                        .collect();
                    swap_pads(board, &pairs)
                        .map(|s| (s, format!("Swap two gates of {des}"), des, nums))
                })
            }
        };
        match result {
            Ok((s, label, des, nums)) => {
                let mut msg = s.summary(board);
                self.apply_edits(&label, s.edits);
                match act {
                    swapwin::SwapAct::Pins(..) if sheets_open => {
                        if self.schem.swap_numbers(&des, &nums) > 0 {
                            msg.push_str("; the sheets were changed to match");
                        }
                    }
                    swapwin::SwapAct::Gates(ga, gb) => {
                        if let Err(e) = self.schem.swap_gates(ga, gb) {
                            msg.push_str(&format!("; the sheets could not be changed: {e}"));
                        } else {
                            msg.push_str("; the sheets were changed to match");
                        }
                    }
                    _ => msg.push_str(
                        "; no schematic is open, so remember the swap before updating the board from it",
                    ),
                }
                self.message = Some((msg, false));
            }
            Err(e) => self.message = Some((e, true)),
        }
    }

    pub fn add_shape(&mut self, ring: Vec<[f64; 2]>) {
        let Some(scene) = &self.scene else { return };
        let board = &scene.board;
        let kind = self.shape.kind;
        let net = if matches!(
            kind,
            trace_core::shape::Kind::Pour | trace_core::shape::Kind::Region
        ) {
            match shapetool::net_for(board, &self.shape.net, self.selected) {
                Ok(n) => n,
                Err(e) => {
                    self.message = Some((e, true));
                    return;
                }
            }
        } else {
            None
        };
        let layer = shapetool::layer_of(self.active).unwrap_or(0);
        let keep = trace_core::LayerRef::keep(self.shape.keep_on, self.shape.keep_out);
        let Some((edits, r)) = trace_core::shape::add_as(board, kind, &ring, layer, net, keep)
        else {
            self.message = Some((
                "A shape needs three corners that enclose some area.".into(),
                true,
            ));
            return;
        };
        let mut label = self.shape.drew(board, layer, net);
        if kind == trace_core::shape::Kind::Pour && net.is_none() {
            label.push_str(" (no net: pick a net first, or type one in the bar)");
        }
        self.apply_edits(&label, edits);
        self.shape.picked = Some(r);
    }

    /// Applies an edit made from the selection, keeping it selected.
    pub(crate) fn sel_edit(&mut self, label: String, edits: Vec<trace_core::edit::Edit>) {
        if edits.is_empty() {
            self.say_locked();
            return;
        }
        let keep = self.edit.sel.clone();
        self.apply_edits(&label, edits);
        self.edit.sel = keep;
        if let Some(s) = &self.scene {
            self.edit.sel.keep_valid(&s.board);
        }
    }

    /// A point on the snap grid, when there is one.
    pub(crate) fn on_grid(&self, p: [f32; 2]) -> [f64; 2] {
        let g = self.grid_snap as f64;
        p.map(|v| {
            let v = v as f64;
            if g > 0.0 {
                (v / g).round() * g
            } else {
                v
            }
        })
    }

    fn select_all(&mut self) {
        if let Some(s) = &self.scene {
            self.edit.sel = trace_core::select::Sel::all(&s.board);
            self.picked = None;
            self.message = Some((canvas::select_hint(&s.board, &self.edit.sel), false));
        }
    }

    fn copy_sel(&mut self, cut: bool) {
        let Some(s) = &self.scene else { return };
        if self.edit.sel.is_empty() {
            self.message = Some((
                "Select something first: click it, Shift+drag a box round it, or Ctrl+A.".into(),
                false,
            ));
            return;
        }
        let clip = trace_core::select::copy(&s.board, &self.edit.sel);
        let what = trace_core::note::describe(&s.board, &self.edit.sel);
        // Something on the system clipboard, or Ctrl+V sends no paste.
        self.ctx.copy_text(format!("Trace: {what}"));
        self.edit.clip = Some(clip);
        if cut {
            self.delete_sel();
            self.message = Some((
                format!("Cut {what}. Ctrl+V pastes it at the cursor, Ctrl+Z undoes."),
                false,
            ));
        } else {
            self.message = Some((
                format!("Copied {what}. Ctrl+V pastes it at the cursor."),
                false,
            ));
        }
    }

    fn paste_clip(&mut self) {
        let (Some(s), Some(clip)) = (&self.scene, &self.edit.clip) else {
            self.message = Some((
                "Nothing copied yet: select something and press Ctrl+C.".into(),
                false,
            ));
            return;
        };
        let at = self
            .cursor
            .map(|[x, y]| [x as f64, y as f64])
            .unwrap_or([clip.origin[0] + 100.0, clip.origin[1] - 100.0]);
        // Parts come without nets (new designators the schematic does
        // not know); tracks and vias alone keep theirs.
        let keep = clip.parts.is_empty();
        let p = trace_core::select::paste(&s.board, clip, at, keep);
        let what = p.sel.describe();
        let names: Vec<String> = p.renamed.iter().map(|(_, b)| b.clone()).collect();
        self.apply_edits(&format!("Pasted {what}"), p.edits);
        self.edit.sel = p.sel;
        self.picked = None;
        if !names.is_empty() {
            let mut list = names.iter().take(6).cloned().collect::<Vec<_>>().join(", ");
            if names.len() > 6 {
                list.push_str(", …");
            }
            self.message = Some((
                format!("Pasted {what} as {list}, with no nets. Ctrl+Z undoes it."),
                false,
            ));
        }
    }

    fn delete_sel(&mut self) {
        let Some(s) = &self.scene else { return };
        let sel = trace_core::select::unlocked(&s.board, &self.edit.sel);
        if sel.is_empty() {
            self.say_locked();
            return;
        }
        let what = trace_core::note::describe(&s.board, &sel);
        let edits = trace_core::select::delete(&s.board, &sel);
        self.edit.sel.clear();
        self.apply_edits(&format!("Deleted {what}"), edits);
    }

    fn nudge_sel(&mut self, dx: f64, dy: f64) {
        let Some(s) = &self.scene else { return };
        let edits = trace_core::select::move_by(&s.board, &self.edit.sel, dx, dy);
        let what = trace_core::note::describe(&s.board, &self.edit.sel);
        self.sel_edit(format!("Moved {what}"), edits);
    }

    /// Flips the selected parts to the other board side (Altium's Flip
    /// Selection), each about its own origin.
    fn flip_sel(&mut self) {
        let Some(s) = &self.scene else { return };
        let edits = trace_core::select::flip_parts(&s.board, &self.edit.sel);
        let n = self.edit.sel.parts.len();
        self.sel_edit(format!("Flipped {n} part(s) to the other side"), edits);
    }

    /// Altium's Move Selection by X, Y: a dialog for an exact offset, in
    /// the shown units unless a unit is typed (mil, mm, in).
    fn move_by_dialog(&mut self, ctx: &egui::Context) {
        let Some(f) = &mut self.move_by else { return };
        let mm = self.studio.mm;
        let unit = if mm { "mm" } else { "mil" };
        let (mut go, mut close) = (false, false);
        egui::Window::new("Move selection by X, Y")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                egui::Grid::new("moveby").show(ui, |ui| {
                    for (k, name) in ["X offset", "Y offset"].into_iter().enumerate() {
                        ui.label(name);
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut f[k])
                                .desired_width(90.0)
                                .hint_text("0"),
                        );
                        if k == 0 && r.ctx.memory(|m| m.focused().is_none()) {
                            r.request_focus();
                        }
                        ui.label(unit);
                        ui.end_row();
                    }
                });
                ui.horizontal(|ui| {
                    go |=
                        ui.button("OK").clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter));
                    close |= ui.button("Cancel").clicked()
                        || ui.input(|i| i.key_pressed(egui::Key::Escape));
                });
            });
        if go {
            let v = |t: &str| {
                if t.trim().is_empty() {
                    Some(0.0)
                } else {
                    allegro::parse_len(t, mm)
                }
            };
            match (v(&f[0]), v(&f[1])) {
                (Some(dx), Some(dy)) => {
                    self.move_by = None;
                    self.nudge_sel(dx as f64, dy as f64);
                }
                _ => {
                    self.message = Some((
                        "Offsets are numbers, with mil, mm or in if not the shown unit.".into(),
                        true,
                    ))
                }
            }
        } else if close {
            self.move_by = None;
        }
    }

    /// Altium's Rotate Selection: turns the selection by a typed angle
    /// (degrees, counter-clockwise) about its centre.
    fn rotate_by_dialog(&mut self, ctx: &egui::Context) {
        let Some(t) = &mut self.rotate_by else { return };
        let (mut go, mut close) = (false, false);
        egui::Window::new("Rotate selection")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Angle");
                    let r = ui.add(egui::TextEdit::singleline(t).desired_width(70.0));
                    if r.ctx.memory(|m| m.focused().is_none()) {
                        r.request_focus();
                    }
                    ui.label("° (counter-clockwise)");
                });
                ui.horizontal(|ui| {
                    go |=
                        ui.button("OK").clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter));
                    close |= ui.button("Cancel").clicked()
                        || ui.input(|i| i.key_pressed(egui::Key::Escape));
                });
            });
        if go {
            match t.trim().trim_end_matches('°').parse::<f64>() {
                Ok(d) => {
                    self.rotate_by = None;
                    self.rotate_sel(d);
                }
                Err(_) => self.message = Some(("The angle is a number of degrees.".into(), true)),
            }
        } else if close {
            self.rotate_by = None;
        }
    }

    fn rotate_sel(&mut self, deg: f64) {
        let Some(s) = &self.scene else { return };
        let edits = trace_core::select::rotate(&s.board, &self.edit.sel, deg, None);
        let what = trace_core::note::describe(&s.board, &self.edit.sel);
        self.sel_edit(format!("Turned {what} {deg}°"), edits);
    }

    fn align_sel(&mut self, how: trace_core::select::Align) {
        let Some(s) = &self.scene else { return };
        let n = self.edit.sel.parts.len() + self.edit.sel.vias.len();
        let need = if matches!(
            how,
            trace_core::select::Align::SpreadX | trace_core::select::Align::SpreadY
        ) {
            3
        } else {
            2
        };
        if n < need {
            self.message = Some((
                format!(
                    "{} needs {need} or more parts or vias selected.",
                    how.label()
                ),
                true,
            ));
            return;
        }
        let edits = trace_core::select::align(&s.board, &self.edit.sel, how);
        if edits.is_empty() {
            self.message = Some(("Already lined up.".into(), false));
            return;
        }
        self.sel_edit(how.label().to_string(), edits);
    }

    /// Marks the selected parts as net ties, or unmarks them when all
    /// already are.
    fn toggle_net_ties(&mut self) {
        let Some(scene) = self.scene.as_mut() else {
            return;
        };
        let names: Vec<String> = self
            .edit
            .sel
            .parts
            .iter()
            .filter_map(|&i| scene.board.components.get(i))
            .map(|c| c.designator.clone())
            .collect();
        let all = names.iter().all(|d| scene.board.net_ties.contains(d));
        trace_core::nettie::set(&mut scene.board, &names, !all);
        self.dirty = true;
        self.after_edit();
        self.message = Some((
            format!(
                "{} {}",
                names.join(" "),
                match (names.len() == 1, all) {
                    (true, false) => "is now a net tie",
                    (true, true) => "is no longer a net tie",
                    (false, false) => "are now net ties",
                    (false, true) => "are no longer net ties",
                },
            ),
            false,
        ));
    }

    /// The 3D view, with the same net and parts lit as on the board.
    fn show_3d(&mut self, ui: &mut egui::Ui) {
        if self.moving.is_none() {
            self.moving_with = None;
        }
        let Some(scene) = &self.scene else {
            return;
        };
        let mm = self.studio.mm;
        let mut lit = view3d::Lit {
            net: self.selected,
            parts: self.edit.sel.parts.clone(),
            ..Default::default()
        };
        self.clear3d.mark(&scene.board, &mut lit);
        if let Some(m) = self.moving.as_ref().filter(|m| !m.floating) {
            let none = Default::default();
            let with = self.moving_with.as_ref().map_or(&none, |s| &s.parts);
            // Moved in the 2D view beside it, that one tells.
            let near = match self.split.idle {
                true => Vec::new(),
                false => self.clear3d.meets(m, with),
            };
            let name = |i: &usize| scene.board.components[*i].designator.clone();
            let me = match with.len() {
                0 => name(&m.index),
                n => format!("{} and {} more", name(&m.index), n - 1),
            };
            self.message = Some(if near.is_empty() && !with.is_empty() {
                (format!("Moving {me}: {}", groupview::HINT), false)
            } else if near.is_empty() {
                (format!("Moving {me}: Space turns it, Ctrl drags its tracks along, Escape puts it back."), false)
            } else {
                let list: Vec<String> = near.iter().map(name).collect();
                (format!("{me} would meet {} here", list.join(", ")), true)
            });
            lit.moving = Some(view3d::Shift {
                part: m.index,
                with: with.clone(),
                from: m.from,
                to: m.to,
                meets: !near.is_empty(),
                rats: match &self.moving_with {
                    None => m.ratsnest(&scene.board),
                    Some(g) => self.carrying.lines(scene, g, &m.carry(), m.stretch),
                },
            });
        }
        let area = ui.available_rect_before_wrap();
        // Beside the 2D view it goes where that one goes, which has the card.
        self.view3d.beside = !self.mode3d;
        let focus = self.focus.filter(|_| self.mode3d);
        let act = view3d::show(&mut self.view3d, scene, ui, &lit, focus, mm);
        if !self.mode3d {
        } else if let Some(n) = lit.net {
            let key = (n, scene.stamp, mm);
            let c = netcard::keep(&mut self.net_card, key, &scene.board, self.imp.stackup());
            let lines: Vec<_> = (c.lines.iter().filter(|l| l.0 != netcard::GO).cloned()).collect();
            netcard::show(ui, area, Vec::new(), &lines);
        } else {
            self.net_card = None;
        }
        let Some(act) = act else { return };
        if act == view3d::Act::Clearance {
            self.clear3d.run();
            return;
        }
        if let view3d::Act::Move(p, how, at, tol) = act {
            return self.move_in_3d(ui, p as usize, how, at, tol);
        }
        self.marker = None;
        self.picked = None;
        self.message = None;
        let bounds = match act {
            view3d::Act::Part(p, more) => {
                let mut item = trace_core::select::Sel::default();
                item.parts.insert(p as usize);
                if more {
                    self.edit.sel.toggle(&item);
                } else {
                    self.edit.sel = item;
                }
                (self.selected, self.whole_net) = (None, None);
                scene.part_bounds(p).map(|[x0, y0, x1, y1]| {
                    let m = (0.2 * (x1 - x0).max(y1 - y0)).max(60.0);
                    [x0 - m, y0 - m, x1 + m, y1 + m]
                })
            }
            view3d::Act::Net(n) => {
                self.edit.sel.clear();
                let n = Some(n).filter(|n| self.selected != Some(*n));
                (self.selected, self.whole_net) = (n, n);
                n.and_then(|n| scene.net_bounds(n))
            }
            view3d::Act::Move(..) | view3d::Act::Clearance => None,
            view3d::Act::Clear => {
                self.edit.sel.clear();
                (self.selected, self.whole_net) = (None, None);
                None
            }
        };
        // Back on the board, it is in view.
        if let Some(b) = bounds {
            self.focus = Some(Focus::Area(b));
            self.view3d.focus = self.focus;
            self.needs_fit = false;
        }
        ui.ctx().request_repaint();
    }

    /// A part dragged in the 3D view, as `canvas` does it on the board.
    fn move_in_3d(
        &mut self,
        ui: &egui::Ui,
        part: usize,
        how: view3d::Hold,
        at: [f64; 2],
        tol: f64,
    ) {
        let Some(scene) = &self.scene else { return };
        self.cursor = Some(at.map(|v| v as f32));
        if how == view3d::Hold::Start {
            if selact::is_locked(&scene.board, part) {
                self.sel_todo = Some(selact::SelAct::Say);
                return;
            }
            // Its union comes along, or all of the parts picked.
            let sel = &self.edit.sel;
            let group = match trace_core::union::of_part(&scene.board, part) {
                Some(u) => Some(trace_core::union::select(&scene.board, u)),
                None => (sel.parts.len() > 1 && sel.parts.contains(&part)).then(|| sel.clone()),
            };
            if let Some(g) = &group {
                self.edit.sel = g.clone();
            }
            let locked = |p: &usize| selact::is_locked(&scene.board, *p);
            if group.as_ref().is_some_and(|g| g.parts.iter().any(locked)) {
                self.sel_todo = Some(selact::SelAct::Say);
                return;
            }
            self.moving_with = group;
            self.clear3d.pick_up(&scene.board, &mut self.view3d);
            self.moving = placing::Moving::start(&scene.board, part, at);
            return;
        }
        let Some(m) = self.moving.as_mut().filter(|m| !m.floating) else {
            return;
        };
        if how == view3d::Hold::Go {
            let mods = ui.input(|i| i.modifiers);
            let free = mods.alt || !self.studio.guides;
            if self.moving_with.is_some() {
                // By whole steps of the grid.
                m.follow(at);
                m.stretch = mods.command;
                let step = self.grid_snap as f64;
                let by = |a: trace_core::Length, b: trace_core::Length| {
                    trace_core::Length::from_mil(
                        a.mil() + placing::on_grid([b.mil() - a.mil(), 0.0], step)[0],
                    )
                };
                (m.to.x, m.to.y) = (by(m.from.x, m.to.x), by(m.from.y, m.to.y));
                return;
            }
            m.follow(at);
            m.line_up(self.grid_snap as f64, if free { -1.0 } else { tol });
            m.stretch = mods.command;
            return;
        }
        let with = self.moving_with.take();
        let Some(m) = self.moving.take().filter(|m| m.moved()) else {
            self.message = None;
            return;
        };
        if let Some(g) = with {
            let edits = (self.carrying).edits(scene, &g, &m.carry(), m.stretch);
            let what = trace_core::note::describe(&scene.board, &g);
            let key = asideview::key(scene.stamp, &m.carry(), false, m.stretch);
            let (edits, also) = match self.studio.aside {
                true => self.aside.take(&scene.board, key, edits),
                false => (edits, String::new()),
            };
            self.apply_edits(&format!("Moved {what}{also}"), edits);
            return;
        }
        let name = scene.board.components[m.index].designator.clone();
        let key = asideview::key(scene.stamp, &m.carry(), m.flips(), m.stretch);
        let (edits, also) = match self.studio.aside {
            true => (self.aside).take(&scene.board, key, m.edits(&scene.board)),
            false => (m.edits(&scene.board), String::new()),
        };
        self.apply_edits(&format!("Moved {name}{also}"), edits);
    }

    fn select_net(&mut self, net: u32, zoom: bool) {
        self.selected = Some(net);
        self.marker = None;
        self.message = None;
        if zoom {
            if let Some(b) = self.scene.as_ref().and_then(|s| s.net_bounds(net)) {
                self.focus = Some(Focus::Area(b));
                self.view3d.focus = None;
                self.needs_fit = false;
            }
        }
    }

    /// Takes the board view to a design rule violation: its layer, its
    /// net selected, a ring around the spot.
    fn show_violation(&mut self, i: usize) {
        let Some(v) = self.drc.list.get(i) else {
            return;
        };
        let (at, layer, net, items) = (v.at, v.layer, v.nets[0], v.items);
        self.mode3d = false;
        self.mode_sch = false;
        match net {
            Some(n) => self.select_net(n, false),
            None => self.selected = None,
        }
        if let Some(l) = layer {
            self.active = Slot::Copper(l);
            self.scroll_tab = true;
        }
        let p = [at[0] as f32, at[1] as f32];
        self.marker = Some(p);
        self.focus = Some(Focus::Point(p, self.view.scale.max(4.0)));
        // Two parts too close: show both of them whole.
        if let Some(s) = &self.scene {
            let parts: Vec<u32> = items
                .iter()
                .filter_map(|it| match it {
                    Some(trace_core::drc::Item::Part(c)) => Some(*c as u32),
                    _ => None,
                })
                .collect();
            let mut area = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
            for q in s.board.geometry.pads.iter() {
                if !q.component.is_some_and(|c| parts.contains(&c)) {
                    continue;
                }
                let r = (q.size_x.mil().max(q.size_y.mil()) / 2.0) as f32;
                let (x, y) = (q.at.x.mil() as f32, q.at.y.mil() as f32);
                area = [
                    area[0].min(x - r),
                    area[1].min(y - r),
                    area[2].max(x + r),
                    area[3].max(y + r),
                ];
            }
            if area[0] <= area[2] {
                let m = 0.15 * (area[2] - area[0]).max(area[3] - area[1]).max(100.0);
                self.focus = Some(Focus::Area([
                    area[0] - m,
                    area[1] - m,
                    area[2] + m,
                    area[3] + m,
                ]));
            }
        }
        self.needs_fit = false;
        self.message = Some((
            self.scene
                .as_ref()
                .map(|s| trace_core::drc::describe(&s.board, &self.drc.list[i]))
                .unwrap_or_default(),
            false,
        ));
    }

    /// The Line tool, drawing `k`.
    fn draw_line(&mut self, k: linetool::Kind) {
        self.go_board();
        self.lines.kind = k;
        self.set_tool(Tool::Line);
    }

    /// The Dimension tool, placing kind `k`.
    fn draw_dim(&mut self, k: Option<trace_core::gauge::Gauge>) {
        self.go_board();
        self.edit.dim_kind = k;
        self.set_tool(Tool::Dimension);
    }

    fn import_dxf(&mut self) {
        let ask = rfd::FileDialog::new().add_filter("DXF drawing", &["dxf"]);
        if let Some(p) = ask.pick_file() {
            self.open_dxf(&p);
        }
    }

    fn open_dxf(&mut self, path: &std::path::Path) {
        self.go_board();
        if let Err(why) = self.dxf.load(path) {
            self.message = Some((why, true));
        } else if self.scene.is_none() {
            self.message = Some(("Open a board first; the DXF goes onto it.".into(), true));
        }
    }

    /// The Shape tool, drawing a shape of kind `k`.
    fn draw_shape(&mut self, k: trace_core::shape::Kind) {
        self.go_board();
        self.shape.kind = k;
        self.shape.mode = shapetool::Mode::Draw;
        self.set_tool(Tool::Shape);
        let what = match k {
            trace_core::shape::Kind::Outline => "the board's new edge",
            trace_core::shape::Kind::BoardCutout => "a board cutout",
            trace_core::shape::Kind::Keepout => "a keepout region",
            _ => "the shape",
        };
        self.message = Some((
            format!("Drawing {what}: click each corner, click the first corner to close it (tick Rectangle in the bar for two-corner rectangles)."),
            false,
        ));
    }

    /// The Shape tool holding the board's edge, to drag its corners.
    fn edit_board_shape(&mut self) {
        self.go_board();
        self.shape.mode = shapetool::Mode::Edit;
        self.set_tool(Tool::Shape);
        self.shape.picked = Some(trace_core::shape::ShapeRef::Outline);
        self.message = Some((
            "Board shape: drag a corner, drag an edge's middle to add a corner, Ctrl+click a corner to remove it.".into(),
            false,
        ));
    }

    /// The board's edge from the selected lines (Altium's Define Board
    /// Shape from Selected Objects): they must join end to end in a ring.
    fn board_shape_from_sel(&mut self) {
        let Some(scene) = &self.scene else { return };
        let g = &scene.board.geometry;
        let mut segs: Vec<[[f64; 2]; 2]> = Vec::new();
        for &i in &self.edit.sel.tracks {
            if let Some(t) = g.tracks.get(i) {
                segs.push([
                    [t.start.x.mil(), t.start.y.mil()],
                    [t.end.x.mil(), t.end.y.mil()],
                ]);
            }
        }
        for &i in &self.edit.sel.arcs {
            if let Some(a) = g.arcs.get(i) {
                let (c, r) = ([a.center.x.mil(), a.center.y.mil()], a.radius.mil());
                let mut sweep = a.end_deg - a.start_deg;
                if sweep <= 0.0 {
                    sweep += 360.0;
                }
                let at = |k: usize| {
                    let t = (a.start_deg + sweep * k as f64 / 16.0).to_radians();
                    [c[0] + r * t.cos(), c[1] + r * t.sin()]
                };
                for k in 0..16 {
                    segs.push([at(k), at(k + 1)]);
                }
            }
        }
        let Some(ring) = trace_core::shape::ring_from_segments(&segs, 1.0) else {
            self.message = Some((
                "The selected lines do not join end to end in one closed ring.".into(),
                true,
            ));
            return;
        };
        let Some((edits, _)) = trace_core::shape::add(
            &scene.board,
            trace_core::shape::Kind::Outline,
            &ring,
            0,
            None,
        ) else {
            return;
        };
        self.apply_edits("Board shape from the selected lines", edits);
    }

    /// Turns on the layers just drawn on.
    pub(crate) fn show_wanted(&mut self) {
        let want = std::mem::take(&mut self.show_slots);
        if let Some(scene) = self.scene.as_mut() {
            for l in scene.layers.iter_mut().filter(|l| want.contains(&l.slot)) {
                l.visible = true;
            }
        }
    }

    /// Gives the board the usual rules of every kind it has none of.
    pub(crate) fn add_usual_rules(&mut self) {
        let Some(s) = &self.scene else { return };
        let before = s.board.rules.clone();
        let after = trace_core::rules::filled(&s.board);
        let n = after.len() - before.len();
        if n == 0 {
            self.message = Some(("The board has rules of every usual kind.".into(), false));
            return;
        }
        let edit = trace_core::edit::Edit::Rules { before, after };
        self.apply_edits(&format!("Added {n} usual rules"), vec![edit]);
    }

    /// The last message, for a while after it came, in what is left of the
    /// status bar.
    fn said(&self, ui: &mut egui::Ui) {
        let (Some((text, bad)), Some(at)) = (&self.message, self.studio.said_at) else {
            return;
        };
        let stay = std::time::Duration::from_secs(if *bad { 15 } else { 10 });
        let Some(left) = stay.checked_sub(at.elapsed()) else {
            return;
        };
        ui.ctx().request_repaint_after(left);
        let color = if *bad {
            Color32::from_rgb(255, 180, 84)
        } else {
            ui.visuals().text_color()
        };
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.add_space(12.0);
            let line = text.lines().next().unwrap_or_default();
            ui.add(egui::Label::new(RichText::new(line).color(color)).truncate())
                .on_hover_text(text);
        });
    }

    /// Options of the Via and Pad tools.
    pub(crate) fn drop_bar(&mut self, ui: &mut egui::Ui, narrow: bool) {
        let Some(scene) = &self.scene else { return };
        if self.tool == Tool::Pad {
            self.drop.pad_bar(ui, narrow);
            return;
        }
        let layers: Vec<String> = (scene.board.stackup.copper_layers())
            .map(|l| l.name.clone())
            .collect();
        let r = &mut self.router;
        self.drop
            .via_bar(ui, &layers, &mut r.via_d, &mut r.via_hole, narrow);
    }

    fn set_tool(&mut self, tool: Tool) {
        self.tool = tool;
        self.measure = None;
        self.bond_from = None;
        self.edit.dim.clear();
        self.lines.pts.clear();
        self.shape.reset();
        self.steps.reset();
        self.steps.picked = None;
        if tool != Tool::Shape {
            self.shape.picked = None;
        }
        self.router.cancel();
        self.router.tune.preview = None;
    }

    /// Shows the footprint editor, with the board's footprints when no
    /// library is open in it.
    fn open_footprints(&mut self) {
        if self.mode_fp {
            self.mode_fp = false;
            return;
        }
        if let Some(scene) = &self.scene {
            if self.fped.is_empty() || (self.fped.from_board && !self.fped.dirty) {
                let title = scene
                    .path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.fped.open_board(&scene.board, &title);
            }
        }
        self.mode_fp = true;
        self.mode3d = false;
        self.mode_sch = false;
    }

    /// Puts a new part with footprint `fp` on the board, in the middle of
    /// the view, and lets it follow the cursor until a click drops it.
    fn place_footprint(&mut self, fp: trace_core::footprint::Footprint, value: &str) {
        self.parts.again = None;
        use trace_core::footprint::{add_parts, next_designator, prefix_for, NewPart};
        let Some(scene) = &self.scene else {
            self.fped
                .set_note("Open a board first to place parts on it.".into(), true);
            return;
        };
        // Designators on the sheets count as taken too.
        let taken: std::collections::HashSet<String> = self
            .schem
            .slots
            .iter()
            .filter_map(|s| s.sheet.as_ref())
            .flat_map(|s| s.drawing.parts.iter())
            .map(|p| p.designator.to_ascii_uppercase())
            .collect();
        let designator = next_designator(&scene.board, &prefix_for(&scene.board, &fp.name), &taken);
        let r = self.view.rect;
        let c = self.view.to_board(r.center());
        let at = [
            (c[0] as f64 / 5.0).round() * 5.0,
            (c[1] as f64 / 5.0).round() * 5.0,
        ];
        let name = fp.name.clone();
        let mut part = NewPart::new(&designator, fp, at);
        if !value.is_empty() {
            part.params.insert("Comment".into(), value.into());
        }
        let Some(edit) = add_parts(&scene.board, &[part]) else {
            return;
        };
        self.apply_edits(&format!("Placed {designator} ({name})"), vec![edit]);
        self.drc.invalidate();
        self.mode_fp = false;
        self.mode3d = false;
        self.mode_sch = false;
        self.tool = Tool::Select;
        if let Some(scene) = &self.scene {
            let index = scene.board.components.len() - 1;
            self.moving = placing::Moving::start(&scene.board, index, at).map(|mut m| {
                m.floating = true;
                m
            });
        }
        self.message = Some((
            format!("Placing {designator}: click to drop it. Space turns it, L flips it, Escape takes it away."),
            false,
        ));
    }

    /// Carries out what the footprint editor asked for.
    fn footprint_pick(&mut self, pick: Option<fpview::Pick>) {
        match pick {
            Some(fpview::Pick::Update(name, fp)) => {
                let Some(scene) = &self.scene else { return };
                let parts = trace_core::footprint::parts_using(&scene.board, &name);
                match trace_core::footprint::replace(&scene.board, &fp, &parts) {
                    Some(edit) => {
                        let n = parts.len();
                        let s = if n == 1 { "" } else { "s" };
                        self.apply_edits(
                            &format!("Gave {n} part{s} the footprint {}", fp.name),
                            vec![edit],
                        );
                        self.drc.invalidate();
                        self.fped.set_note(
                            format!(
                                "Updated {n} part{s} on the board. Ctrl+Z on the board undoes it."
                            ),
                            false,
                        );
                    }
                    None => self
                        .fped
                        .set_note("No part on the board uses it.".into(), true),
                }
            }
            Some(fpview::Pick::Place(fp)) => self.place_footprint(fp, ""),
            Some(fpview::Pick::Message(text, err)) => self.fped.set_note(text, err),
            None => {}
        }
    }

    /// The standard bar: files, undo, zoom, views and the analysis windows.
    fn toolbar(&mut self, ui: &mut egui::Ui) {
        use toolbar::{button, divider, Icon};
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let has_board = self.scene.is_some();
            let board2d = has_board && !self.mode3d && !self.mode_sch && !self.mode_fp;
            if button(ui, Icon::Open, false, true, "Open a board or schematic (Ctrl+O)").clicked() {
                self.open_dialog();
            }
            let sch = self.mode_sch && !self.mode_fp;
            if sch {
                if button(ui, Icon::Save, false, true, "Save the schematic (Ctrl+S)").clicked() {
                    self.schem.command(schview::SchCmd::Save);
                }
            } else if button(ui, Icon::Save, false, has_board, "Save the board (Ctrl+S)").clicked() {
                self.save_board();
            }
            divider(ui);
            if sch {
                if button(ui, Icon::Cut, false, self.schem.has_sel(), "Cut (Ctrl+X)").clicked() {
                    self.schem.command(schview::SchCmd::Cut);
                }
                if button(ui, Icon::Copy, false, self.schem.has_sel(), "Copy (Ctrl+C)").clicked() {
                    self.schem.command(schview::SchCmd::Copy);
                }
                if button(ui, Icon::Paste, false, true, "Paste (Ctrl+V)").clicked() {
                    self.schem.command(schview::SchCmd::Paste);
                }
            } else {
                let any = board2d && !self.edit.sel.is_empty();
                if button(ui, Icon::Cut, false, any, "Cut (Ctrl+X)").clicked() {
                    self.copy_sel(true);
                }
                if button(ui, Icon::Copy, false, any, "Copy (Ctrl+C)").clicked() {
                    self.copy_sel(false);
                }
                if button(ui, Icon::Paste, false, board2d && self.edit.clip.is_some(), "Paste (Ctrl+V)").clicked() {
                    self.paste_clip();
                }
            }
            divider(ui);
            if sch {
                if button(ui, Icon::Undo, false, self.schem.can_undo(), "Undo (Ctrl+Z)").clicked() {
                    self.schem.command(schview::SchCmd::Undo);
                }
                if button(ui, Icon::Redo, false, self.schem.can_redo(), "Redo (Ctrl+Y)").clicked() {
                    self.schem.command(schview::SchCmd::Redo);
                }
            } else {
                let idle = self.router.active.is_none();
                let undo = self.router.history.undo_label().map(|l| format!("Undo: {l} (Ctrl+Z)"));
                let redo = self.router.history.redo_label().map(|l| format!("Redo: {l} (Ctrl+Y)"));
                if button(ui, Icon::Undo, false, idle && undo.is_some(), undo.as_deref().unwrap_or("Undo (Ctrl+Z)")).clicked() {
                    self.undo();
                }
                if button(ui, Icon::Redo, false, idle && redo.is_some(), redo.as_deref().unwrap_or("Redo (Ctrl+Y)")).clicked() {
                    self.redo();
                }
            }
            divider(ui);
            if sch {
                if button(ui, Icon::Fit, false, true, "Fit the sheet in the window (F)").clicked() {
                    self.schem.command(schview::SchCmd::Fit);
                }
                if button(ui, Icon::ZoomIn, false, true, "Zoom in (scroll up)").clicked() {
                    self.schem.command(schview::SchCmd::Zoom(1.5));
                }
                if button(ui, Icon::ZoomOut, false, true, "Zoom out (scroll down)").clicked() {
                    self.schem.command(schview::SchCmd::Zoom(1.0 / 1.5));
                }
            } else {
                if button(ui, Icon::Fit, false, board2d, "Fit the board in the window (F)").clicked() {
                    self.needs_fit = true;
                }
                if button(ui, Icon::ZoomIn, false, board2d, "Zoom in (scroll up)").clicked() {
                    self.zoom_by(1.5);
                }
                if button(ui, Icon::ZoomOut, false, board2d, "Zoom out (scroll down)").clicked() {
                    self.zoom_by(1.0 / 1.5);
                }
                if button(ui, Icon::Flip, self.view.flip, board2d, "View from the bottom (B)").clicked() {
                    self.view.flip = !self.view.flip;
                    self.needs_fit = true;
                }
            }
            divider(ui);
            if button(ui, Icon::Board, board2d, has_board, "Board view (2D)").clicked() {
                self.mode3d = false;
                self.mode_sch = false;
                self.mode_fp = false;
            }
            if button(ui, Icon::View3d, has_board && self.mode3d && !self.mode_sch && !self.mode_fp, has_board, "3D view of the assembled board (3)").clicked() {
                self.mode3d = true;
                self.mode_sch = false;
                self.mode_fp = false;
            }
            if button(ui, Icon::Schematic, self.mode_sch && !self.mode_fp, !self.schem.is_empty(), "Schematic sheets (S)").clicked() {
                self.mode_sch = true;
                self.mode3d = false;
                self.mode_fp = false;
            }
            if button(ui, Icon::Footprint, self.mode_fp, has_board || !self.fped.is_empty(), "Footprint editor: the board's footprints, or open a .PcbLib or .tracelib library").clicked() {
                self.open_footprints();
            }
            divider(ui);
            if button(ui, Icon::Constraints, self.cm.open, has_board, "Constraint Manager: length, match, skew and via limits (C)").clicked() {
                self.cm.open = !self.cm.open;
            }
            if button(ui, Icon::Impedance, self.imp.open, has_board, "Impedance: stack-up, widths for target impedance, and each pair's impedance (I)").clicked() {
                self.imp.open = !self.imp.open;
            }
            if button(ui, Icon::Drc, self.drc.open, has_board, "Design Rule Check: clearance, short circuits, width and unrouted nets, live as you edit (D)").clicked() {
                self.drc.open = !self.drc.open;
            }
            divider(ui);
            ui.spacing_mut().item_spacing.x = 8.0;
            if self.mode_fp {
                ui.label(
                    RichText::new(
                        "Click to select, drag to move. P places pads, L draws lines, Delete removes, arrows nudge. Ctrl+Z undoes, Ctrl+S saves the library. F fits.",
                    )
                    .weak(),
                );
                return;
            }
            if self.mode_sch {
                ui.label(
                    RichText::new(
                        "Click a wire or pin to select its net on the board too. Drag parts to move them (Space turns, Delete removes). W draws wires, N places net labels, Ctrl+Z undoes, Ctrl+S saves. F fits.",
                    )
                    .weak(),
                );
                return;
            }
            if self.mode3d {
                ui.label(
                    RichText::new(
                        "Drag to turn, right-drag to pan, scroll to zoom. Click lights a part or net, M measures. T top, B flip, F whole board.",
                    )
                    .weak(),
                );
                return;
            }
            if !has_board {
                return;
            }
            // Options of the current tool, as Altium's Properties panel shows them.
            if self.props_visible()
                && matches!(
                    self.tool,
                    Tool::Route
                        | Tool::Tune
                        | Tool::Text
                        | Tool::Dimension
                        | Tool::Line
                        | Tool::Shape
                        | Tool::Via
                        | Tool::Pad
                )
            {
                ui.label(RichText::new("The tool's options are in the Properties panel.").weak());
                return;
            }
            if self.tool == Tool::Route {
                self.route_bar(ui);
                return;
            }
            if self.tool == Tool::Tune {
                self.tune_bar(ui);
                return;
            }
            if self.tool == Tool::Text {
                self.edit.text_bar(ui, false);
                return;
            }
            if self.tool == Tool::Dimension {
                self.edit.dim_bar(ui, false);
                return;
            }
            if self.tool == Tool::Line {
                self.lines.bar(ui, false);
                return;
            }
            if matches!(self.tool, Tool::Via | Tool::Pad) {
                self.drop_bar(ui, false);
                return;
            }
            if self.tool == Tool::Shape {
                if let Some(s) = &self.scene {
                    self.shape.bar(ui, &s.board, false);
                }
                return;
            }
            let hint = match (self.tool, self.measure) {
                (Tool::Cut, _) => "Point at a track to see the board cut across it, click to keep the cut, drag to cut along a line.",
                (Tool::Measure, None) => "Click the first point.",
                (Tool::Measure, Some(Measure { b: None, .. })) => "Click the second point.",
                (Tool::Measure, Some(_)) => "Click to start a new measurement, Esc to clear.",
                (Tool::Step, _) => "Board step: choose how to draw it and how deep it goes in the Board step card; Ctrl+click picks a step, Esc to leave.",
                (Tool::Bond, _) if self.bond_from.is_none() => {
                    "Bond wire: click the pad on the die (the ball end)."
                }
                (Tool::Bond, _) => "Bond wire: click the pad on the board (the wedge end); Esc to cancel.",
                _ => "Drag a part to move it (Space turns, L flips), Shift+drag to select a box, Ctrl+click to add, drag elsewhere to pan, scroll to zoom.",
            };
            if self.tool == Tool::Select {
                self.search_box(ui);
                return;
            }
            ui.label(RichText::new(hint).weak());
        });
    }

    fn zoom_by(&mut self, k: f32) {
        let c = self.view.to_board(self.view.rect.center());
        self.view
            .center_on(c, (self.view.scale * k).clamp(0.002, 50.0));
    }

    /// The Active Bar floating over the top of the board, as Altium's: one
    /// button per group of tools, each with its drop-down (the small
    /// triangle, or a right-click).
    fn active_bar(&mut self, ctx: &egui::Context) {
        use crate::router::TuneMode;
        use toolbar::{divider, group, Icon};
        use trace_core::select::Align;
        use trace_core::shape::Kind;
        #[derive(Clone, Copy)]
        enum Act {
            Line(linetool::Kind),
            Dim(Option<trace_core::gauge::Gauge>),
            Tool(Tool),
            Filter,
            Similar,
            All,
            Clear,
            Rotate(f64),
            MoveBy,
            FlipParts,
            RotateBy,
            Swap,
            ToGrid,
            Delete,
            Align(Align),
            Command(&'static str),
            Pairs(bool),
            Tune(TuneMode),
            Via,
            Unroute,
            Stitch,
            Teardrops,
            Tests,
            Autoroute,
            Fanout,
            Shape(Kind),
            ShapeEdit,
            Mode3d,
            Clear3d,
            Area3d,
        }
        let mut act: Option<Act> = None;
        let both = self.split.with.and(self.split.whole);
        let rect = both.unwrap_or(self.view.rect);
        let t = self.tool;
        let pairs = self.router.pairs;
        let routing = self.router.active.is_some();
        let any = !self.edit.sel.is_empty();
        let parts = !self.edit.sel.parts.is_empty();
        let two = self.edit.sel.parts.len() == 2;
        let net = self.selected.is_some();
        let shape_kind = self.shape.kind;
        let mi = |ui: &mut egui::Ui, act: &mut Option<Act>, on: bool, label: &str, a: Act| {
            if ui.add_enabled(on, egui::Button::new(label)).clicked() {
                *act = Some(a);
            }
        };
        egui::Area::new(egui::Id::new("active_bar"))
            .order(egui::Order::Middle)
            .pivot(egui::Align2::CENTER_TOP)
            .fixed_pos(egui::pos2(rect.center().x, rect.top() + 8.0))
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(Color32::from_rgba_unmultiplied(28, 31, 37, 236))
                    .stroke(Stroke::new(1.0f32, Color32::from_gray(62)))
                    .rounding(6.0)
                    .inner_margin(egui::Margin::symmetric(6.0, 4.0))
                    .shadow(egui::epaint::Shadow {
                        offset: egui::vec2(0.0, 2.0),
                        blur: 8.0,
                        spread: 0.0,
                        color: Color32::from_black_alpha(90),
                    })
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            let a = &mut act;
                            // 1. Selection filter.
                            if group(ui, Icon::Filter, false, true, "Selection filter: select by a query (PCB Filter)", |ui| {
                                mi(ui, a, true, "PCB Filter (query)…", Act::Filter);
                                mi(ui, a, true, "Find Similar Objects…", Act::Similar);
                            }) {
                                *a = Some(Act::Filter);
                            }
                            divider(ui);
                            // 2. Select.
                            if group(ui, Icon::Select, t == Tool::Select, true, "Select: click copper to select its net, drag a box to select inside it", |ui| {
                                mi(ui, a, true, "Select (box, click)", Act::Tool(Tool::Select));
                                mi(ui, a, true, "Select all", Act::All);
                                mi(ui, a, true, "Find Similar Objects…", Act::Similar);
                                mi(ui, a, any, "Clear selection", Act::Clear);
                            }) {
                                *a = Some(Act::Tool(Tool::Select));
                            }
                            // 3. Move.
                            if group(ui, Icon::Move, false, true, "Move: drag the selection with the Select tool; rotate it", |ui| {
                                mi(ui, a, true, "Drag to move (Select tool)", Act::Tool(Tool::Select));
                                mi(ui, a, any, "Rotate selection 90°", Act::Rotate(90.0));
                                mi(ui, a, any, "Rotate selection −90°", Act::Rotate(-90.0));
                                mi(ui, a, any, "Move selection by X, Y…", Act::MoveBy);
                                mi(ui, a, parts, "Flip selected parts to the other side", Act::FlipParts);
                                mi(ui, a, any, "Rotate selection by…", Act::RotateBy);
                                mi(ui, a, two, "Swap the two selected parts", Act::Swap);
                                mi(ui, a, any, "Delete selection", Act::Delete);
                            }) {
                                *a = Some(if any { Act::Rotate(90.0) } else { Act::Tool(Tool::Select) });
                            }
                            // 4. Align.
                            if group(ui, Icon::Align, false, any, "Align the selected parts", |ui| {
                                for (k, how) in Align::ALL.into_iter().enumerate() {
                                    if k == 4 || k == 6 {
                                        ui.separator();
                                    }
                                    mi(ui, a, any, how.label(), Act::Align(how));
                                }
                                ui.separator();
                                mi(ui, a, parts, "Align parts to the snap grid", Act::ToGrid);
                            }) {
                                *a = Some(Act::Align(Align::Left));
                            }
                            divider(ui);
                            // 5. Place component.
                            if group(ui, Icon::Component, false, true, "Place a component (P, C)", |ui| {
                                mi(ui, a, true, "Component…", Act::Command("Component"));
                                mi(ui, a, true, "Test points…", Act::Tests);
                            }) {
                                *a = Some(Act::Command("Component"));
                            }
                            // 6. Route.
                            if group(ui, Icon::Route, t == Tool::Route, true, "Interactive routing (X)", |ui| {
                                mi(ui, a, true, "Interactive routing", Act::Pairs(false));
                                mi(ui, a, true, "Interactive differential pair routing", Act::Pairs(true));
                                ui.separator();
                                mi(ui, a, true, "Auto route…", Act::Autoroute);
                                mi(ui, a, true, "Fanout…", Act::Fanout);
                                mi(ui, a, true, "Gloss and teardrops…", Act::Teardrops);
                                ui.separator();
                                mi(ui, a, net && !routing, "Unroute selected net", Act::Unroute);
                            }) {
                                *a = Some(Act::Pairs(pairs));
                            }
                            // 7. Tune.
                            if group(ui, Icon::Tune, t == Tool::Tune, true, "Length tuning: meanders to the target length (T)", |ui| {
                                mi(ui, a, true, "Interactive length tuning", Act::Tune(TuneMode::Single));
                                mi(ui, a, true, "Interactive diff pair length tuning", Act::Tune(TuneMode::Pair));
                                mi(ui, a, true, "Interactive diff pair phase tuning", Act::Tune(TuneMode::Phase));
                            }) {
                                *a = Some(Act::Tune(TuneMode::Single));
                            }
                            // 8. Pad and via.
                            if group(ui, Icon::Via, matches!(t, Tool::Via | Tool::Pad), true, "Place a via; while routing, a via and on one layer down (V; Shift+V up)", |ui| {
                                mi(ui, a, true, "Via", Act::Tool(Tool::Via));
                                mi(ui, a, true, "Pad or mounting hole", Act::Tool(Tool::Pad));
                                mi(ui, a, routing, "Via (while routing)", Act::Via);
                                mi(ui, a, true, "Via stitching and fences…", Act::Stitch);
                                mi(ui, a, true, "Teardrops…", Act::Teardrops);
                            }) {
                                *a = Some(if routing { Act::Via } else { Act::Tool(Tool::Via) });
                            }
                            divider(ui);
                            // 9. Fill, polygon pour, region.
                            let shape_on = t == Tool::Shape;
                            if group(ui, Icon::Fill, shape_on && matches!(shape_kind, Kind::Pour | Kind::Region), true, "Polygon pour, solid region, cutout, board outline", |ui| {
                                mi(ui, a, true, "Polygon pour", Act::Shape(Kind::Pour));
                                mi(ui, a, true, "Solid region (fill)", Act::Shape(Kind::Region));
                                mi(ui, a, true, "Polygon pour cutout", Act::Shape(Kind::Cutout));
                                mi(ui, a, true, "Board outline", Act::Shape(Kind::Outline));
                                mi(ui, a, true, "Board cutout", Act::Shape(Kind::BoardCutout));
                                mi(ui, a, true, "Board step", Act::Tool(Tool::Step));
                            }) {
                                *a = Some(Act::Shape(Kind::Pour));
                            }
                            // 10. Keepout.
                            if group(ui, Icon::Keepout, shape_on && shape_kind == Kind::Keepout, true, "Keepout: no copper, tracks or vias inside", |ui| {
                                mi(ui, a, true, "Keepout region", Act::Shape(Kind::Keepout));
                            }) {
                                *a = Some(Act::Shape(Kind::Keepout));
                            }
                            // 11. Edit shapes.
                            if group(ui, Icon::Shape, false, true, "Edit shapes: drag corners and edges of pours, regions, keepouts", |ui| {
                                mi(ui, a, true, "Edit shapes", Act::ShapeEdit);
                            }) {
                                *a = Some(Act::ShapeEdit);
                            }
                            divider(ui);
                            // 12. Dimension.
                            if group(ui, Icon::Dimension, t == Tool::Dimension, true, "Place a dimension", |ui| {
                                for k in editing::DIM_KINDS {
                                    let name = k.map_or("Linear dimension", |k| k.label());
                                    mi(ui, a, true, name, Act::Dim(k));
                                }
                                mi(ui, a, true, "Measure distance", Act::Tool(Tool::Measure));
                            }) {
                                *a = Some(Act::Tool(Tool::Dimension));
                            }
                            // 13. String.
                            if group(ui, Icon::Text, t == Tool::Text, true, "Place a string (text)", |ui| {
                                mi(ui, a, true, "String", Act::Tool(Tool::Text));
                            }) {
                                *a = Some(Act::Tool(Tool::Text));
                            }
                            // Lines off copper.
                            if group(ui, Icon::Drawing, t == Tool::Line, true, "Draw lines, rectangles, circles and arcs on the overlay, mechanical, mask or keep-out layers", |ui| {
                                for k in linetool::Kind::ALL {
                                    mi(ui, a, true, k.label(), Act::Line(k));
                                }
                            }) {
                                *a = Some(Act::Tool(Tool::Line));
                            }
                            // 14. Measure and bond wires.
                            if group(ui, Icon::Measure, matches!(t, Tool::Measure | Tool::Bond | Tool::Cut), true, "Measure distance (M)", |ui| {
                                mi(ui, a, true, "Measure distance", Act::Tool(Tool::Measure));
                                mi(ui, a, true, "Cut across the board (K)", Act::Tool(Tool::Cut));
                                mi(ui, a, true, "Bond wire", Act::Tool(Tool::Bond));
                            }) {
                                *a = Some(Act::Tool(Tool::Measure));
                            }
                            // 15. 3D.
                            if group(ui, Icon::Body3d, false, true, "3D layout: the assembled board with its part bodies (3)", |ui| {
                                mi(ui, a, true, "3D layout", Act::Mode3d);
                                mi(ui, a, true, "3D model of an area…", Act::Area3d);
                                mi(ui, a, true, "3D clearance…", Act::Clear3d);
                            }) {
                                *a = Some(Act::Mode3d);
                            }
                        });
                    });
            });
        let Some(act) = act else { return };
        match act {
            Act::Tool(tool) => self.set_tool(tool),
            Act::Filter => self.studio.show(crate::studio::Pane::Filter),
            Act::Similar => self.find_similar(),
            Act::All => self.select_all(),
            Act::Clear => self.edit.sel.clear(),
            Act::Rotate(d) => self.rotate_sel(d),
            Act::MoveBy => self.move_by = Some([String::new(), String::new()]),
            Act::FlipParts => self.flip_sel(),
            Act::RotateBy => self.rotate_by = Some("45".into()),
            Act::Swap => {
                if let Some(s) = &self.scene {
                    let edits = trace_core::select::swap_parts(&s.board, &self.edit.sel);
                    self.sel_edit("Swapped two parts".into(), edits);
                }
            }
            Act::ToGrid => {
                let step = self.grid_snap as f64;
                if step <= 0.0 {
                    self.message = Some((
                        "Set a snap grid first (Options pane, or the command grid N).".into(),
                        true,
                    ));
                } else if let Some(s) = &self.scene {
                    let edits = trace_core::select::parts_to_grid(&s.board, &self.edit.sel, step);
                    self.sel_edit(format!("Parts onto the {step} mil grid"), edits);
                }
            }
            Act::Delete => self.delete_sel(),
            Act::Align(how) => self.align_sel(how),
            Act::Command(c) => self.run_command(c),
            Act::Pairs(p) => {
                self.set_tool(Tool::Route);
                self.router.pairs = p;
            }
            Act::Tune(m) => {
                self.router.tune.mode = m;
                self.set_tool(Tool::Tune);
            }
            Act::Via => self.place_via(false),
            Act::Unroute => self.unroute_selected(),
            Act::Stitch => self.stitch.open = true,
            Act::Line(k) => self.draw_line(k),
            Act::Dim(k) => self.draw_dim(k),
            Act::Teardrops => self.tidy.open = true,
            Act::Tests => self.tests.open = true,
            Act::Autoroute => self.autoroute.open = true,
            Act::Fanout => self.fan.open = true,
            Act::Shape(k) => self.draw_shape(k),
            Act::ShapeEdit => {
                self.shape.mode = shapetool::Mode::Edit;
                self.set_tool(Tool::Shape);
            }
            Act::Mode3d => {
                self.go_board();
                self.mode3d = true;
            }
            Act::Area3d => {
                self.go_board();
                self.mode3d = false;
                self.box3d = true;
                self.message = Some((
                    "Drag a box over the area to see in 3D (Escape cancels).".into(),
                    false,
                ));
            }
            Act::Clear3d => self.clear3d.open = true,
        }
    }

    /// Layer tabs under the board, as in Altium: click a copper tab to make
    /// it the current layer, right-click any tab to show or hide it.
    fn layer_tabs(&mut self, ui: &mut egui::Ui) {
        let single = self.single.is_some();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if toolbar::text_toggle(ui, "LS", single, "Single layer mode: show only the current layer (Shift+S)").clicked() {
                self.set_single(!single);
            }
            ui.add_space(4.0);
            let Some(scene) = &mut self.scene else { return };
            let mut new_active = None;
            let mut keepout = false;
            let active = self.active;
            let scroll_tab = self.scroll_tab;
            // One tab: what a click on it does.
            let mut over = None;
            // Short of room, the overlays and the like go by Altium's short
            // names, so that the copper tabs keep theirs.
            let wide = |n: &str| n.chars().count() as f32 * 6.6 + 30.0;
            let all: f32 = scene.layers.iter().map(|l| wide(&l.name)).sum();
            let tight = all > ui.available_width();
            let mut tab = |ui: &mut egui::Ui, l: &mut scene::Layer| {
                let name = match l.slot {
                    Slot::TopSilk if tight => "TO",
                    Slot::BottomSilk if tight => "BO",
                    Slot::TopMask if tight => "TS",
                    Slot::BottomMask if tight => "BS",
                    Slot::Keepout if tight => "KO",
                    Slot::Mechanical if tight => "M1",
                    _ => l.name.as_str(),
                };
                let current = l.slot == active;
                let copper = matches!(l.slot, Slot::Copper(_));
                let ko = l.slot == Slot::Keepout;
                let r = toolbar::layer_tab(ui, name, l.color, current, l.visible)
                    .on_hover_text(if copper {
                        "Click: make this the current layer. Right-click: show or hide. Rest here: see it alone. + / - change layer."
                    } else if ko {
                        "Keep-Out layer. Click: draw a keepout region (no copper, tracks or vias inside). Right-click: show or hide."
                    } else {
                        "Click or right-click: show or hide"
                    });
                if r.hovered() {
                    over = Some(l.slot);
                }
                if name != l.name {
                    r.clone().on_hover_text(&l.name);
                }
                if current && r.rect.width() > 0.0 && scroll_tab {
                    r.scroll_to_me(None);
                }
                if r.clicked() && ko {
                    keepout = true;
                    l.visible = true;
                } else if r.clicked() && copper {
                    new_active = Some(l.slot);
                    l.visible = true;
                } else if (r.clicked() && !copper) || r.secondary_clicked() {
                    l.visible = !l.visible;
                }
            };
            // The overlay, keep-out and mechanical tabs stay in sight at the
            // right, as Altium keeps them; the copper tabs scroll.
            let pinned = |s: Slot| {
                matches!(
                    s,
                    Slot::TopSilk
                        | Slot::BottomSilk
                        | Slot::Keepout
                        | Slot::TopMask
                        | Slot::BottomMask
                        | Slot::Mechanical
                )
            };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for l in scene.layers.iter_mut().rev().filter(|l| pinned(l.slot)) {
                    tab(ui, l);
                }
                ui.add_space(6.0);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    egui::ScrollArea::horizontal()
                        .id_salt("layer_tabs")
                        .scroll_bar_visibility(
                            egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                        )
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                for l in scene.layers.iter_mut().filter(|l| !pinned(l.slot)) {
                                    tab(ui, l);
                                }
                            });
                        });
                });
            });
            self.scroll_tab = false;
            self.over_tab = over;
            if let Some(slot) = new_active {
                self.active = slot;
            }
            if keepout {
                self.draw_shape(trace_core::shape::Kind::Keepout);
            }
        });
    }

    /// Resting on a layer's tab shows that layer alone, until the pointer
    /// moves off. Gives what to put back once the board is drawn.
    fn peek_layer(&mut self, ctx: &egui::Context) -> Option<(Slot, Vec<bool>)> {
        let now = ctx.input(|i| i.time);
        let busy = self.router.active.is_some() || self.moving.is_some();
        let over = self.over_tab.take().filter(|_| !busy);
        let since = match (over, self.peek) {
            (Some(s), Some((p, t))) if p == s => t,
            _ => now,
        };
        self.peek = over.map(|s| (s, since));
        let slot = over?;
        let wait = 0.35 - (now - since);
        if wait > 0.0 {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait + 0.01));
            return None;
        }
        let scene = self.scene.as_mut()?;
        let shown = scene.layers.iter().map(|l| l.visible).collect();
        for l in &mut scene.layers {
            l.visible = l.slot == slot
                || matches!(slot, Slot::Copper(_)) && matches!(l.slot, Slot::Vias | Slot::Pours);
        }
        let active = self.active;
        if matches!(slot, Slot::Copper(_)) {
            self.active = slot;
        }
        Some((active, shown))
    }

    /// Turns single layer mode on (only the current copper layer, its pours
    /// and vias shown) or off (the layers shown before come back).
    fn set_single(&mut self, on: bool) {
        let Some(scene) = &mut self.scene else { return };
        if on {
            if self.single.is_none() {
                self.single = Some(scene.layers.iter().map(|l| (l.slot, l.visible)).collect());
            }
        } else if let Some(saved) = self.single.take() {
            for l in scene.layers.iter_mut() {
                if let Some((_, v)) = saved.iter().find(|(s, _)| *s == l.slot) {
                    l.visible = *v;
                }
            }
        }
    }

    /// Keeps single layer mode showing the current layer as it changes.
    fn apply_single(&mut self) {
        if self.single.is_none() {
            return;
        }
        let Some(scene) = &mut self.scene else { return };
        for l in scene.layers.iter_mut() {
            l.visible = l.slot == self.active || l.slot == Slot::Vias || l.slot == Slot::Pours;
        }
    }

    /// Finishes the route along the way ahead.
    fn take_ahead(&mut self) {
        let Some(scene) = &self.scene else { return };
        match self.ahead.take(&self.router) {
            Some(way) => {
                if let Some(edits) = self.router.go_on(&scene.board, &way) {
                    self.apply_edits("Routed a track", edits);
                }
            }
            None => {
                let s = "No way ahead to take from here";
                self.message = Some((s.into(), false));
            }
        }
    }

    /// Drops a via while routing and carries on one layer down (or up).
    fn place_via(&mut self, up: bool) {
        let Some(layer) = self.router.active.as_ref().map(|a| a.layer()) else {
            return;
        };
        let Some(next) = self.next_copper(layer, up) else {
            return;
        };
        let Some(scene) = self.scene.as_ref() else {
            return;
        };
        self.router.via(&scene.board, next);
        if self
            .router
            .active
            .as_ref()
            .is_some_and(|a| a.layer() == next)
        {
            self.active = Slot::Copper(next);
        }
    }

    fn unroute_selected(&mut self) {
        if let (Some(n), Some(scene)) = (self.selected, &self.scene) {
            let edits = router::unroute(&scene.board, n);
            let name = scene.board.nets[n as usize].name.clone();
            self.apply_edits(&format!("Unrouted {name}"), edits);
        }
    }

    fn tune_bar(&mut self, ui: &mut egui::Ui) {
        use crate::router::TuneMode;
        use trace_core::route::TuneStyle;
        let t = &mut self.router.tune;
        egui::ComboBox::from_id_salt("tune_mode")
            .width(130.0)
            .selected_text(t.mode.label())
            .show_ui(ui, |ui| {
                for m in TuneMode::ALL {
                    ui.selectable_value(&mut t.mode, m, m.label())
                        .on_hover_text(m.tip());
                }
            })
            .response
            .on_hover_text("What to tune (Shift+T cycles)");
        egui::ComboBox::from_id_salt("tune_style")
            .width(90.0)
            .selected_text(t.style.style.label())
            .show_ui(ui, |ui| {
                for st in TuneStyle::ALL {
                    ui.selectable_value(&mut t.style.style, st, st.label());
                }
            })
            .response
            .on_hover_text("Run of the bumps (Tab cycles)");
        ui.end_row();
        ui.label("Bends");
        egui::ComboBox::from_id_salt("tune_bend")
            .width(70.0)
            .selected_text(if t.style.round { "Arc" } else { "Miter" })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut t.style.round, false, "Miter")
                    .on_hover_text("Each bend cut by a straight piece at the miter angle");
                ui.selectable_value(&mut t.style.round, true, "Arc")
                    .on_hover_text("Each bend a curve");
            })
            .response
            .on_hover_text("How every bend is made; bends are never square");
        if !t.style.round {
            ui.add(
                egui::DragValue::new(&mut t.style.angle)
                    .speed(0.5)
                    .range(10.0..=80.0)
                    .max_decimals(1)
                    .suffix("°"),
            )
            .on_hover_text("Miter angle to the track: 45° cuts evenly, less gives a longer, flatter cut along the track (5 and 6 change it)");
        }
        let mut pct = t.style.size * 100.0;
        if ui
            .add(
                egui::DragValue::new(&mut pct)
                    .speed(1.0)
                    .range(10.0..=100.0)
                    .max_decimals(0)
                    .suffix(" %"),
            )
            .on_hover_text(if t.style.round {
                "Curve size: how much of the room at each bend the arc takes; 100 % gives semicircles over tall enough bumps (7 and 8 change it)"
            } else {
                "Miter size: how much of the room at each bend the cut takes (7 and 8 change it)"
            })
            .changed()
        {
            t.style.size = pct / 100.0;
        }
        ui.end_row();
        if t.mode != TuneMode::Phase {
            let mut own = t.target.is_some();
            ui.checkbox(&mut own, "Target")
                .on_hover_text("Off: the target comes from the Constraint Manager (matched groups, minimum lengths, pair partners)");
            if own != t.target.is_some() {
                t.target = own.then(|| t.preview.as_ref().map(|p| p.target).unwrap_or(1000.0));
            }
            if let Some(v) = t.target.as_mut() {
                ui.add(
                    egui::DragValue::new(v)
                        .speed(1.0)
                        .range(1.0..=100_000.0)
                        .max_decimals(1)
                        .suffix(" mil"),
                );
            } else {
                ui.label(RichText::new("from constraints").weak());
            }
        } else {
            ui.label(RichText::new("target: partner's length").weak());
        }
        ui.label("Height");
        let auto = |v: f64, _| {
            if v <= 0.0 {
                "auto".into()
            } else {
                format!("{v:.1} mil")
            }
        };
        if t.mode == TuneMode::Phase {
            ui.add(
                egui::DragValue::new(&mut t.phase_amp)
                    .speed(0.5)
                    .range(0.0..=200.0)
                    .max_decimals(1)
                    .custom_formatter(auto),
            )
            .on_hover_text(
                "Height of the phase bumps; auto is 3 × the track width (3 and 4 change it)",
            );
        } else {
            ui.add(
                egui::DragValue::new(&mut t.amp)
                    .speed(0.5)
                    .range(2.0..=1000.0)
                    .max_decimals(1)
                    .suffix(" mil"),
            )
            .on_hover_text("Largest height of a meander bump (3 and 4 change it)");
        }
        ui.label("Spacing");
        ui.add(
            egui::DragValue::new(&mut t.space)
                .speed(0.5)
                .range(0.0..=1000.0)
                .max_decimals(1)
                .custom_formatter(auto),
        )
        .on_hover_text(
            "Centre-to-centre distance between bump sides; auto is 4 × the track width (a 3W gap). 1 and 2 change it",
        );
        ui.end_row();
        let text = match (&t.preview, &self.router.message) {
            (Some(p), _) => {
                let g = &p.gauge;
                let mut s = format!("{} ({})", g.text(), p.why);
                let short = if g.phase {
                    g.after.abs()
                } else {
                    g.goal - g.after
                };
                if p.added <= 0.0 {
                    s.push_str(" · this track is too short for bumps at this spacing; lower Spacing or pick a longer track");
                } else if short > g.tol.max(0.5) {
                    s.push_str(&format!(" · {short:.1} mil short, tune another track too"));
                }
                if p.hit.is_some() {
                    s.push_str(" · too close to other copper");
                }
                RichText::new(s).color(if p.hit.is_some() {
                    Color32::from_rgb(255, 120, 100)
                } else if g.ok() {
                    Color32::from_rgb(120, 220, 140)
                } else {
                    Color32::from_rgb(255, 220, 120)
                })
            }
            (None, Some(m)) => RichText::new(m).color(Color32::from_rgb(255, 120, 100)),
            (None, None) => RichText::new(match t.mode {
                TuneMode::Phase => "Point at the shorter leg of a pair and click to add phase bumps · Space: other side",
                TuneMode::Pair => "Point at a straight run of a pair and click to meander both legs · Space: other side",
                TuneMode::Single => "Point at a straight track of the net and click to add meanders · Space: other side",
            })
            .weak(),
        };
        ui.label(text);
    }

    /// Keys while tuning, as in Altium: 1/2 spacing down/up, 3/4 height
    /// down/up, 5/6 miter angle, 7/8 bend size, Tab the
    /// bump run, Shift+T the mode.
    fn tune_keys(&mut self, ctx: &egui::Context) {
        use crate::router::TuneMode;
        use trace_core::route::TuneStyle;
        if ctx.wants_keyboard_input() {
            return;
        }
        let (k1, k2, k3, k4, tab, mode) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::Num1),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Num2),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Num3),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Num4),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Tab),
                i.consume_key(egui::Modifiers::SHIFT, egui::Key::T),
            )
        });
        let (k5, k6, k7, k8) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::Num5),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Num6),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Num7),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Num8),
            )
        });
        let t = &mut self.router.tune;
        let width = t.preview.as_ref().map_or(5.0, |p| p.width);
        let step = (width / 2.0).max(1.0);
        if k1 || k2 {
            let now = if t.space > 0.0 { t.space } else { 4.0 * width };
            t.space = (now + if k2 { step } else { -step }).max(width + 1.0);
        }
        if k3 || k4 {
            let d = if k4 { step } else { -step };
            if t.mode == TuneMode::Phase {
                let now = if t.phase_amp > 0.0 {
                    t.phase_amp
                } else {
                    3.0 * width
                };
                t.phase_amp = (now + d).max(width);
            } else {
                t.amp = (t.amp + d).max(2.0 * width);
            }
        }
        if tab {
            let i = TuneStyle::ALL
                .iter()
                .position(|s| *s == t.style.style)
                .unwrap_or(0);
            t.style.style = TuneStyle::ALL[(i + 1) % TuneStyle::ALL.len()];
        }
        if k5 || k6 {
            t.style.angle = (t.style.angle + if k6 { 5.0 } else { -5.0 }).clamp(10.0, 80.0);
        }
        if k7 || k8 {
            t.style.size = (t.style.size + if k8 { 0.1 } else { -0.1 }).clamp(0.1, 1.0);
        }
        if mode {
            let i = TuneMode::ALL.iter().position(|m| *m == t.mode).unwrap_or(0);
            t.mode = TuneMode::ALL[(i + 1) % TuneMode::ALL.len()];
        }
    }

    fn route_bar(&mut self, ui: &mut egui::Ui) {
        let n = self
            .scene
            .as_ref()
            .map(|s| s.board.stackup.copper_layers().count().max(1) as u8)
            .unwrap_or(2);
        let new_span = &mut self.new_span;
        let r = &mut self.router;
        let mm = |ui: &mut egui::Ui, v: &mut f64, label: &str, tip: &str| {
            ui.label(label);
            ui.add(
                egui::DragValue::new(v)
                    .speed(0.1)
                    .range(1.0..=500.0)
                    .max_decimals(2)
                    .suffix(" mil"),
            )
            .on_hover_text(tip);
        };
        ui.checkbox(&mut r.rule_sizes, "Rule sizes").on_hover_text(
            "Each route starts at its net's width, clearance and via from the design rules \
             (Design > Rules), the highest priority rule that takes the net. Off keeps the sizes typed here",
        );
        if let Some(note) = r.active.as_ref().and(r.rule_note.as_ref()) {
            ui.label(RichText::new(note).weak()).on_hover_text(note);
        }
        ui.end_row();
        ui.checkbox(&mut r.pairs, "Pairs")
            .on_hover_text("Starting on a net of a differential pair routes both nets together, at the width and gap the Impedance window works out for the pair");
        let pair = r.active.as_ref().and_then(|a| {
            let (w, g) = a.pair.as_ref()?.sizes.get(a.layer() as usize).copied()?;
            Some((a.pair.as_ref()?.name.clone(), w, g))
        });
        if let Some((name, w, g)) = pair {
            ui.label(RichText::new(format!("{name}: {w:.2} mil, gap {g:.2} mil")).strong());
        } else {
            mm(ui, &mut r.width, "Width", "Track width");
        }
        ui.end_row();
        mm(
            ui,
            &mut r.clearance,
            "Clearance",
            "Gap kept to copper of other nets",
        );
        mm(
            ui,
            &mut r.bus_gap,
            "Bus gap",
            "Gap between neighbouring tracks of a bus (Ctrl+click several pads to route a bus)",
        );
        let mut match_bus = false;
        if !r.last_bus.is_empty()
            && ui
                .button("Match bus")
                .on_hover_text(
                    "Bring every net of the bus placed last to the length of its longest net \
                     (or the tuning target), with meanders where they fit",
                )
                .clicked()
        {
            match_bus = true;
        }
        // Which via a layer change places, and its size.
        let name = |k: &trace_core::route::ViaKind| {
            format!("L{}-L{} {}", k.from + 1, k.to + 1, k.kind_name(n))
        };
        let through = r.through(n);
        let shown = match r.via_choice {
            None => "Auto".to_string(),
            Some(i) => r.kinds.get(i).map(name).unwrap_or_else(|| name(&through)),
        };
        ui.end_row();
        ui.label("Via");
        egui::ComboBox::from_id_salt("via_kind")
            .width(150.0)
            .selected_text(shown)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut r.via_choice, None, "Auto")
                    .on_hover_text("The narrowest via, or stack of microvias and buried vias, that joins the two layers");
                for (i, k) in r.kinds.iter().enumerate() {
                    ui.selectable_value(&mut r.via_choice, Some(i), name(k));
                }
                ui.selectable_value(&mut r.via_choice, Some(r.kinds.len()), name(&through));
            })
            .response
            .on_hover_text("V places this via and goes on to the next layer");
        let tip = if r.via_choice.is_none() || r.via_choice == Some(r.kinds.len()) {
            "Through via pad diameter"
        } else {
            "Via pad diameter"
        };
        let (d, h) = match r.via_choice.and_then(|i| r.kinds.get_mut(i)) {
            Some(k) => (&mut k.diameter, &mut k.hole),
            None => (&mut r.via_d, &mut r.via_hole),
        };
        ui.end_row();
        mm(ui, d, "Pad", tip);
        mm(ui, h, "hole", "Via drill");
        ui.menu_button("+", |ui| {
            ui.label("Add a blind or buried via");
            ui.horizontal(|ui| {
                ui.label("from L");
                ui.add(egui::DragValue::new(&mut new_span.0).range(1..=n));
                ui.label("to L");
                ui.add(egui::DragValue::new(&mut new_span.1).range(1..=n));
            });
            let (a, b) = (
                new_span.0.min(new_span.1) - 1,
                new_span.0.max(new_span.1) - 1,
            );
            let exists = a == b
                || (a == 0 && b + 1 >= n)
                || r.kinds.iter().any(|k| k.from == a && k.to == b);
            if ui.add_enabled(!exists, egui::Button::new("Add")).clicked() {
                // Microvias are small; others take the through size.
                let micro = b == a + 1;
                r.kinds.push(trace_core::route::ViaKind {
                    from: a,
                    to: b,
                    diameter: if micro { 10.0 } else { r.via_d },
                    hole: if micro { 4.0 } else { r.via_hole },
                });
                r.kinds.sort_by_key(|k| (k.to - k.from, k.from));
                r.via_choice = None;
                ui.close_menu();
            }
        })
        .response
        .on_hover_text(
            "Add a via span the board does not use yet (microvias, blind and buried vias)",
        );
        ui.end_row();
        egui::ComboBox::from_id_salt("corner")
            .width(90.0)
            .selected_text(r.corner.label())
            .show_ui(ui, |ui| {
                use trace_core::route::Corner;
                for c in [Corner::Line45, Corner::Arc45, Corner::Line90, Corner::Arc90, Corner::Any] {
                    ui.selectable_value(&mut r.corner, c, c.label());
                }
            })
            .response
            .on_hover_text("Corner style: Shift+Space cycles, Space flips the bend, , and . size round corners");
        ui.end_row();
        egui::ComboBox::from_id_salt("route_mode")
            .width(150.0)
            .selected_text(r.mode.label())
            .show_ui(ui, |ui| {
                use crate::router::Mode;
                for m in Mode::ALL {
                    ui.selectable_value(&mut r.mode, m, m.label());
                }
            })
            .response
            .on_hover_text(
                "What the route does with copper of other nets in its way: Shift+R cycles",
            );
        ui.end_row();
        let layer = r.active.as_ref().map(|a| a.layer()).or(match self.active {
            Slot::Copper(i) => Some(i),
            _ => None,
        });
        if let (Some(l), Some(scene)) = (layer, &self.scene) {
            if let Some(name) = scene.board.stackup.copper_layers().nth(l as usize) {
                ui.label(RichText::new(&name.name).strong());
            }
        }
        let gathered = format!(
            "Bus: {} nets. Ctrl+click more pads, click to route them, Esc to clear.",
            self.router.bus.len()
        );
        let hint = match &self.router.active {
            None if !self.router.bus.is_empty() => gathered.as_str(),
            None => "Click a pad, via or track end to start; Ctrl+click several pads to route a bus.",
            Some(_) => "Click: corner · Shift+Space: corner style · Space: flip bend · Shift+R: obstacles · V / Shift+V: via · Backspace: undo · Enter: finish · Esc: cancel",
        };
        match &self.router.message {
            Some(m) => ui.label(RichText::new(m).color(Color32::from_rgb(255, 120, 100))),
            None => ui.label(RichText::new(hint).weak()),
        };
        if match_bus {
            self.match_bus();
        }
    }

    /// Matches the lengths of the bus placed last.
    fn match_bus(&mut self) {
        let Some(scene) = &self.scene else { return };
        let board = &scene.board;
        let nets = self.router.last_bus.clone();
        let t = &self.router.tune;
        let space = (t.space > 0.0).then_some(t.space);
        let m = trace_core::bus::match_lengths(
            board,
            &nets,
            t.target,
            &trace_core::bus::TuneOpts {
                amp: t.amp,
                space,
                clearance: self.router.clearance,
                shape: t.style,
            },
        );
        let name = |n: u32| board.nets[n as usize].name.clone();
        let short: Vec<String> = m
            .short(1.0)
            .map(|t| format!("{} ({:.1} mil short)", name(t.net), m.target - t.after))
            .collect();
        let tuned = m.nets.iter().filter(|t| t.after > t.before + 0.5).count();
        let text = if short.is_empty() {
            format!(
                "Matched {} nets to {:.1} mil. Ctrl+Z undoes it.",
                nets.len(),
                m.target
            )
        } else {
            format!(
                "Matched to {:.1} mil; no room for meanders on {}",
                m.target,
                short.join(", ")
            )
        };
        let bad = !short.is_empty();
        if !m.edits.is_empty() {
            self.apply_edits(&format!("Matched bus lengths ({tuned} nets)"), m.edits);
        }
        self.message = Some((text, bad));
    }

    fn side_panel(&mut self, ui: &mut egui::Ui) {
        if self.mode_fp {
            let pick = self
                .fped
                .side_panel(ui, self.scene.as_ref().map(|s| &s.board));
            self.footprint_pick(pick);
            return;
        }
        if self.mode_sch {
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .hint_text("Find a part or net (Enter)")
                    .desired_width(f32::INFINITY),
            );
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                self.find_in_schematic();
            }
            self.schem.side_panel(
                ui,
                self.selected,
                self.scene.as_ref(),
                &self.fped.lib.footprints,
            );
            if let Some((text, true)) = &self.message {
                ui.colored_label(Color32::from_rgb(240, 96, 96), text.clone());
            }
            if self.scene.is_some() {
                ui.separator();
                if let Some(n) = self.selected {
                    let name = self
                        .scene
                        .as_ref()
                        .and_then(|s| s.board.nets.get(n as usize))
                        .map(|x| x.name.clone())
                        .unwrap_or_default();
                    ui.label(format!("Board net {name}"));
                    if ui.button("Show on board").clicked() {
                        self.mode_sch = false;
                        self.mode3d = false;
                        self.select_net(n, true);
                    }
                } else if let Some((text, false)) = &self.message {
                    ui.label(text.clone());
                    if self.marker.is_some() && ui.button("Show on board").clicked() {
                        self.mode_sch = false;
                        self.mode3d = false;
                        if let Some(p) = self.marker {
                            self.focus = Some(Focus::Point(p, 3.0));
                            self.needs_fit = false;
                        }
                    }
                }
            }
            return;
        }
        let Some(scene) = &self.scene else {
            ui.add_space(12.0);
            ui.label("No board open.");
            if ui.button("Open board…").clicked() {
                self.open_dialog();
            }
            if ui.button("Open Gerber or ODB++ folder…").clicked() {
                self.open_folder_dialog();
            }
            ui.label(
                RichText::new(
                    "Or drop a board, a Gerber .zip, a folder or several Gerber files here.",
                )
                .weak(),
            );
            return;
        };
        let b = &scene.board;
        let name = scene
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        ui.add_space(6.0);
        ui.heading(name);
        let open = b.nets.iter().filter(|n| n.is_open()).count();
        let thickness = b.stackup.total_thickness();
        ui.label(
            RichText::new(format!(
                "{} copper layers{}\n{} parts · {} nets · {} pairs\n{} nets still open",
                scene.copper_count,
                if thickness.0 > 0 {
                    format!(" · {:.2} mm", thickness.mm())
                } else {
                    String::new()
                },
                b.components.len(),
                b.nets.len(),
                b.diff_pairs.len(),
                open
            ))
            .weak(),
        );
        if let Some(imp) = &scene.import {
            egui::CollapsingHeader::new(
                RichText::new(format!("Rebuilt from {} files", imp.files.len())).small(),
            )
            .id_salt("import")
            .show(ui, |ui| {
                ui.label(
                    RichText::new(format!("Nets: {}", imp.nets_from))
                        .small()
                        .weak(),
                );
                egui::Grid::new("import_files")
                    .num_columns(2)
                    .spacing([8.0, 2.0])
                    .show(ui, |ui| {
                        for (file, role, why) in &imp.files {
                            let short = file.rsplit('/').next().unwrap_or(file);
                            ui.label(RichText::new(short).small()).on_hover_text(file);
                            ui.label(RichText::new(role).small().weak())
                                .on_hover_text(why);
                            ui.end_row();
                        }
                    });
                for w in imp.warnings.iter().take(5) {
                    ui.label(
                        RichText::new(w)
                            .small()
                            .color(Color32::from_rgb(255, 180, 84)),
                    );
                }
            });
        }
        ui.add_space(6.0);
        let resp = ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .hint_text("Find a net or part")
                .desired_width(f32::INFINITY),
        );
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            self.find();
        }
        if let Some((m, err)) = &self.message {
            ui.label(RichText::new(m).color(if *err {
                Color32::from_rgb(255, 180, 84)
            } else {
                ui.visuals().text_color()
            }));
        }
        if let Some(m) = self.measure {
            ui.separator();
            ui.label(RichText::new("MEASURE").small().weak());
            let b = m.b.or(self.cursor).unwrap_or(m.a);
            let (dx, dy) = (b[0] - m.a[0], b[1] - m.a[1]);
            let d = dx.hypot(dy);
            egui::Grid::new("measure")
                .num_columns(2)
                .spacing([12.0, 3.0])
                .show(ui, |ui| {
                    for (k, v) in [("Distance", d), ("Δx", dx.abs()), ("Δy", dy.abs())] {
                        ui.label(RichText::new(k).weak());
                        ui.label(format!("{v:.2} mil · {:.4} mm", v * 0.0254));
                        ui.end_row();
                    }
                });
        }
        ui.separator();
        self.net_info(ui);
    }

    fn net_info(&mut self, ui: &mut egui::Ui) {
        let Some(scene) = &self.scene else { return };
        let Some(id) = self.selected else {
            ui.label(RichText::new("Click a track, pad or via to select its net.").weak());
            return;
        };
        let Some(net) = scene.board.nets.get(id as usize) else {
            return;
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(&net.name).strong().size(15.0));
            if !self.schem.is_empty() && ui.small_button("Show in schematic").clicked() {
                if self.schem.reveal(id, scene) {
                    self.mode_sch = true;
                    self.mode3d = false;
                } else {
                    self.message = Some(("This net is not on any sheet.".into(), true));
                }
            }
        });
        let warn = Color32::from_rgb(255, 180, 84);
        egui::Grid::new("net")
            .num_columns(2)
            .spacing([12.0, 3.0])
            .show(ui, |ui| {
                ui.label(RichText::new("Length").weak());
                ui.label(format!(
                    "{:.1} mil · {:.2} mm",
                    net.total_length().mil(),
                    net.total_length().mm()
                ));
                ui.end_row();
                if scene.board.stackup.total_thickness().0 > 0 {
                    ui.label(RichText::new("Via barrels").weak());
                    ui.label(format!(
                        "{:.1} mil ({} vias)",
                        net.via_length.mil(),
                        net.vias
                    ));
                } else {
                    ui.label(RichText::new("Vias").weak());
                    ui.label(net.vias.to_string());
                }
                ui.end_row();
                ui.label(RichText::new("Routing").weak());
                let (text, bad) = if net.pads < 2 {
                    ("single pad".to_string(), false)
                } else if net.pieces <= 1 {
                    (format!("complete, {} pads", net.pads), false)
                } else if net.pieces == net.pads {
                    ("not routed".to_string(), true)
                } else {
                    (format!("open: {} separate pieces", net.pieces), true)
                };
                ui.label(if bad {
                    RichText::new(text).color(warn)
                } else {
                    RichText::new(text)
                });
                ui.end_row();
                if let Some((pair, other)) = scene.pair_of.get(&net.name) {
                    if let Some(o) = scene.board.net(other) {
                        let skew = (net.total_length().mil() - o.total_length().mil()).abs();
                        ui.label(RichText::new("Pair").weak());
                        ui.label(pair);
                        ui.end_row();
                        ui.label(RichText::new("Partner").weak());
                        ui.label(format!("{other} ({:.1} mil)", o.total_length().mil()));
                        ui.end_row();
                        ui.label(RichText::new("Skew").weak());
                        let t = format!("{skew:.1} mil");
                        ui.label(if skew > 5.0 {
                            RichText::new(t).color(warn)
                        } else {
                            RichText::new(t)
                        });
                        ui.end_row();
                    }
                }
            });
    }

    fn pairs_panel(&mut self, ui: &mut egui::Ui) {
        let Some(scene) = &self.scene else { return };
        let mut rows = pair_rows(scene);
        if self.pair_sort_skew {
            rows.sort_by(|a, b| {
                (a.status.rank(), b.skew)
                    .partial_cmp(&(b.status.rank(), a.skew))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        } else {
            rows.sort_by(|a, b| a.name.cmp(&b.name));
        }
        let done = rows
            .iter()
            .filter(|r| r.status != PairStatus::Open && r.status != PairStatus::Unrouted)
            .count();
        let over = rows.iter().filter(|r| r.status == PairStatus::Over).count();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Differential pairs").strong());
            ui.label(
                RichText::new(format!(
                    "{} fully routed ({} over 5 mil) · {} open",
                    done,
                    over,
                    rows.len() - done
                ))
                .weak(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.selectable_value(&mut self.pair_sort_skew, false, "By name");
                ui.selectable_value(&mut self.pair_sort_skew, true, "By problem");
            });
        });
        let mut clicked = None;
        egui::ScrollArea::vertical()
            .id_salt("pairs")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Grid::new("pairs_grid")
                    .striped(true)
                    .num_columns(6)
                    .spacing([18.0, 2.0])
                    .show(ui, |ui| {
                        for h in ["Pair", "P (mil)", "N (mil)", "Skew", "Vias", "Status"] {
                            ui.label(RichText::new(h).weak());
                        }
                        ui.end_row();
                        for r in &rows {
                            let selected = self.selected.is_some_and(|s| {
                                scene
                                    .board
                                    .nets
                                    .get(s as usize)
                                    .is_some_and(|n| n.name == r.pos || n.name == r.neg)
                            });
                            if ui.selectable_label(selected, &r.name).clicked() {
                                clicked = scene.net_by_name.get(&r.pos).copied();
                            }
                            ui.label(format!("{:.1}", r.p_len));
                            ui.label(format!("{:.1}", r.n_len));
                            ui.label(format!("{:.1}", r.skew));
                            ui.label(format!("{}/{}", r.p_vias, r.n_vias));
                            ui.label(RichText::new(r.status.label()).color(r.status.color(ui)));
                            ui.end_row();
                        }
                    });
            });
        if let Some(n) = clicked {
            self.select_net(n, true);
        }
    }
}

pub const MEASURE: Color32 = Color32::from_rgb(255, 214, 10);

/// One-line summary of a measurement.
pub fn measure_text(a: [f32; 2], b: [f32; 2]) -> Option<String> {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let d = dx.hypot(dy);
    Some(format!(
        "Measured {d:.2} mil · {:.4} mm   (Δx {:.2}, Δy {:.2} mil)",
        d * 0.0254,
        dx.abs(),
        dy.abs()
    ))
}

#[derive(PartialEq, Clone, Copy)]
enum PairStatus {
    Over,
    Ok,
    Open,
    Unrouted,
}

impl PairStatus {
    fn label(self) -> &'static str {
        match self {
            PairStatus::Over => "over 5 mil",
            PairStatus::Ok => "ok",
            PairStatus::Open => "open",
            PairStatus::Unrouted => "not routed",
        }
    }
    fn rank(self) -> u8 {
        match self {
            PairStatus::Over => 0,
            PairStatus::Open => 1,
            PairStatus::Ok => 2,
            PairStatus::Unrouted => 3,
        }
    }
    fn color(self, ui: &egui::Ui) -> Color32 {
        match self {
            PairStatus::Over | PairStatus::Open => Color32::from_rgb(255, 180, 84),
            PairStatus::Ok => Color32::from_rgb(127, 209, 127),
            PairStatus::Unrouted => ui.visuals().weak_text_color(),
        }
    }
}

struct PairRow {
    name: String,
    pos: String,
    neg: String,
    p_len: f64,
    n_len: f64,
    skew: f64,
    p_vias: usize,
    n_vias: usize,
    status: PairStatus,
}

fn pair_rows(scene: &Scene) -> Vec<PairRow> {
    let b = &scene.board;
    b.diff_pairs
        .iter()
        .filter_map(|p| {
            let (pn, nn) = (b.net(&p.positive)?, b.net(&p.negative)?);
            let (p_len, n_len) = (pn.total_length().mil(), nn.total_length().mil());
            let skew = (p_len - n_len).abs();
            let status = if pn.routed_length.0 == 0 && nn.routed_length.0 == 0 {
                PairStatus::Unrouted
            } else if !pn.is_complete()
                || !nn.is_complete()
                || pn.routed_length.0 == 0
                || nn.routed_length.0 == 0
            {
                PairStatus::Open
            } else if skew > 5.0 {
                PairStatus::Over
            } else {
                PairStatus::Ok
            };
            Some(PairRow {
                name: p.name.clone(),
                pos: p.positive.clone(),
                neg: p.negative.clone(),
                p_len,
                n_len,
                skew,
                p_vias: pn.vias,
                n_vias: nn.vias,
                status,
            })
        })
        .collect()
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.studio_tick();
        self.poll_repour();
        // Part models start reading as soon as a board is open, so the 3D
        // view is ready by the time it is shown.
        if let Some(scene) = &self.scene {
            self.view3d.preload(&scene.board.geometry);
        }
        // The design rule check follows the board in the background; not
        // while a re-pour is still to come, which would change it again.
        self.drc.asked = self.walk.open;
        if self.repour.is_none() {
            if let Some(scene) = self.scene.as_mut() {
                self.drc.tick(&mut scene.board, self.generation, ctx);
                self.air.tick(&mut scene.board, self.generation, ctx);
            }
        }
        // Files dropped on the window.
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        self.open_many(dropped);
        // Unsaved edits: mark the title, and ask before closing.
        if self.dirty != self.title_dirty {
            self.title_dirty = self.dirty;
            let name = self
                .scene
                .as_ref()
                .and_then(|_| self.board_name())
                .unwrap_or_default();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(if self.dirty {
                format!(
                    "● {name} (edited) - Trace Studio {}",
                    env!("CARGO_PKG_VERSION")
                )
            } else {
                concat!("Trace Studio ", env!("CARGO_PKG_VERSION")).to_string()
            }));
        }
        self.keep_windows(ctx);
        self.keep_tick(ctx);
        self.move_by_dialog(ctx);
        self.script_window(ctx);
        self.rotate_by_dialog(ctx);
        if let Some(act) = self.sel_todo.take() {
            self.sel_act(act);
            ctx.request_repaint();
        }
        self.array_window(ctx);
        self.new_window(ctx);
        self.part_window(ctx);
        let typing = ctx.wants_keyboard_input();
        let board2d = !self.mode3d && !self.mode_sch && !self.mode_fp && !self.studio.home;
        // Altium's keys: P and U open the Place and Route key menus,
        // Ctrl+W routes, Ctrl+M measures, Q switches mil and mm.
        self.accel_keys(ctx, board2d && self.scene.is_some(), typing);
        if !typing && board2d && self.scene.is_some() {
            self.selection_memory(ctx);
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, egui::Key::F)) {
                self.find_similar();
            }
        }
        if !self.mode_sch && !self.mode_fp && self.scene.is_some() && !self.schem.symedit.open {
            let k = egui::Key::S;
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, k)) {
                self.save_board();
            }
        }
        if !typing {
            let (route_w, measure_m, units_q) = ctx.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::COMMAND, egui::Key::W),
                    i.consume_key(egui::Modifiers::COMMAND, egui::Key::M),
                    plain_key(i, egui::Key::Q),
                )
            });
            if route_w && self.scene.is_some() {
                self.go_board();
                self.mode3d = false;
                self.run_command("Interactive routing");
            }
            if measure_m && self.scene.is_some() {
                self.go_board();
                self.mode3d = false;
                self.set_tool(Tool::Measure);
            }
            let board = self.scene.is_some() && !self.mode_sch && !self.mode_fp && !self.mode3d;
            if board && ctx.input_mut(|i| plain_key(i, egui::Key::Backslash)) {
                self.split_next();
            }
            if board && ctx.input_mut(|i| plain_key(i, egui::Key::K)) {
                self.cut.clear();
                self.set_tool(match self.tool {
                    Tool::Cut => Tool::Select,
                    _ => Tool::Cut,
                });
            }
            if board && ctx.input_mut(|i| plain_key(i, egui::Key::N)) {
                use airlines::Which;
                self.air.which = match self.air.which {
                    Which::All => Which::Net,
                    Which::Net => Which::None,
                    Which::None => Which::All,
                };
                let what = self.air.which.label();
                self.message = Some((format!("Connection lines: {}", what.to_lowercase()), false));
            }
            if units_q {
                self.studio.mm = !self.studio.mm;
                self.message = Some((
                    format!("Units: {}", if self.studio.mm { "mm" } else { "mil" }),
                    false,
                ));
            }
        }
        // Layer keys, as in Altium: Shift+S single layer mode, + and - the
        // next and previous copper layer.
        let step = self.cmd.layer_step.take();
        if board2d && self.scene.is_some() && (!typing || step.is_some()) {
            let (mut single, mut next, mut prev) = ctx.input_mut(|i| {
                // Keys, or the characters (a numpad or layout that sends
                // only text).
                let text = |c: &str| {
                    i.events
                        .iter()
                        .any(|e| matches!(e, egui::Event::Text(t) if t == c))
                };
                let plus = i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals);
                let minus = i.key_pressed(egui::Key::Minus);
                let (tp, tm) = (text("+"), text("-"));
                (
                    i.consume_key(egui::Modifiers::SHIFT, egui::Key::S),
                    plus || (!minus && tp),
                    minus || (!plus && tm),
                )
            });
            if typing {
                (single, next, prev) = (false, false, false);
            }
            if let Some(down) = step {
                next = down;
                prev = !down;
            }
            if single {
                self.set_single(self.single.is_none());
            }
            if (next || prev) && self.router.active.is_none() {
                if let Slot::Copper(l) = self.active {
                    if let Some(n) = self.next_copper_any(l, prev) {
                        self.active = Slot::Copper(n);
                        self.scroll_tab = true;
                    }
                }
            }
        }
        self.apply_single();
        if let (Some(scene), Some(_)) = (&self.scene, &self.open_move) {
            let (r, dx, dy, sc) = self.open_move.take().unwrap();
            let b = &scene.board;
            if let Some(i) = b.components.iter().position(|c| c.designator == r) {
                if let Some(p) = trace_core::place::Placement::of(b, i) {
                    let at = [p.x.mil(), p.y.mil()];
                    self.moving = placing::Moving::start(b, i, at).map(|mut m| {
                        m.follow([at[0] + dx, at[1] + dy]);
                        m.floating = true;
                        m
                    });
                    self.needs_fit = false;
                    self.focus = Some(Focus::Point([(at[0] + dx) as f32, (at[1] + dy) as f32], sc));
                }
            }
        }
        // Space turns a dragged selection with parts in it about the pointer.
        if self.edit.dragging.is_none() || self.edit.sel.parts.is_empty() {
            self.edit.turned = 0.0;
        } else if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Space)) {
            self.edit.turned = (self.edit.turned + 90.0) % 360.0;
        }
        // Keys while dragging a part, as in Altium: Space turns it, L flips
        // it to the other side, Escape puts it back.
        if self.moving.is_some() {
            let (turn, flip, back) = ctx.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Space),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::L),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
                )
            });
            // Arrows step the part by the snap grid (else 5 mil), ten with Shift.
            let (arrows, shift) = ctx.input_mut(|i| {
                let a = [
                    (egui::Key::ArrowLeft, [-1.0, 0.0]),
                    (egui::Key::ArrowRight, [1.0, 0.0]),
                    (egui::Key::ArrowUp, [0.0, 1.0]),
                    (egui::Key::ArrowDown, [0.0, -1.0]),
                ]
                .into_iter()
                .filter(|(k, _)| i.consume_key(egui::Modifiers::NONE, *k))
                .fold([0.0f64, 0.0], |a, (_, d)| [a[0] + d[0], a[1] + d[1]]);
                (a, i.modifiers.shift)
            });
            let step = if self.grid_snap > 0.0 {
                self.grid_snap as f64
            } else {
                self.edit.nudge
            } * if shift { 10.0 } else { 1.0 };
            let at = self.cursor.map(|[x, y]| [x as f64, y as f64]);
            if let (Some(m), Some(at)) = (self.moving.as_mut(), at) {
                if arrows != [0.0, 0.0] {
                    m.kick = [m.kick[0] + arrows[0] * step, m.kick[1] + arrows[1] * step];
                    m.follow(at);
                    m.snap_to(self.grid_snap as f64);
                }
                if turn {
                    m.rotate(at);
                }
                // A group stays on its side.
                if flip && self.moving_with.is_none() {
                    m.flip(at);
                }
            }
            if back {
                self.parts.again = None;
                if self.moving.take().is_some_and(|m| m.floating) {
                    // A part just placed: Escape takes it away again.
                    self.undo();
                    self.message = Some(("Placing cancelled.".into(), false));
                } else {
                    self.message = Some(("Move cancelled.".into(), false));
                }
            }
        }
        // The window turns Ctrl+C, Ctrl+X and Ctrl+V into copy, cut and
        // paste events rather than keys; on Windows Shift+Delete is a cut
        // too, which here still unroutes the selected net.
        let (ev_copy, ev_cut, ev_paste, shift_cut) = if board2d && !typing {
            ctx.input_mut(|i| {
                let m = i.modifiers;
                let mut out = (false, false, false, false);
                i.events.retain(|e| match e {
                    egui::Event::Copy => {
                        out.0 = true;
                        false
                    }
                    egui::Event::Cut if m.shift && !m.command => {
                        out.3 = true;
                        false
                    }
                    egui::Event::Cut => {
                        out.1 = true;
                        false
                    }
                    egui::Event::Paste(_) => {
                        out.2 = true;
                        false
                    }
                    _ => true,
                });
                out
            })
        } else {
            (false, false, false, false)
        };
        if shift_cut && self.scene.is_some() && self.router.active.is_none() {
            self.unroute_selected();
        }
        // Keys for the selection: Ctrl+A, Ctrl+C, Ctrl+X, Ctrl+V, Ctrl+R,
        // Delete and the arrows.
        if board2d
            && self.scene.is_some()
            && !typing
            && self.tool == Tool::Select
            && self.router.active.is_none()
            && self.moving.is_none()
        {
            use egui::{Key, Modifiers as M};
            let has = !self.edit.sel.is_empty();
            let (all, copy, cut, paste, turn, del, arrows, shift) = ctx.input_mut(|i| {
                let shift = i.modifiers.shift;
                let arrows = [
                    (Key::ArrowLeft, [-1.0, 0.0]),
                    (Key::ArrowRight, [1.0, 0.0]),
                    (Key::ArrowUp, [0.0, 1.0]),
                    (Key::ArrowDown, [0.0, -1.0]),
                ]
                .into_iter()
                .filter(|(k, _)| has && i.consume_key(M::NONE, *k))
                .fold([0.0f64, 0.0], |a, (_, d)| [a[0] + d[0], a[1] + d[1]]);
                (
                    i.consume_key(M::COMMAND, Key::A),
                    i.consume_key(M::COMMAND, Key::C),
                    i.consume_key(M::COMMAND, Key::X),
                    i.consume_key(M::COMMAND, Key::V),
                    has && i.consume_key(M::COMMAND, Key::R),
                    has && !shift && i.consume_key(M::NONE, Key::Delete),
                    arrows,
                    shift,
                )
            });
            if all {
                self.select_all();
            }
            let (copy, cut, paste) = (copy || ev_copy, cut || ev_cut, paste || ev_paste);
            if copy || cut {
                self.copy_sel(cut);
            }
            if paste {
                self.paste_clip();
            }
            if turn {
                self.rotate_sel(90.0);
            }
            if del {
                self.delete_sel();
            }
            if arrows != [0.0, 0.0] {
                // One snap grid step when a grid is set (Altium), else 5 mil.
                let base = if self.grid_snap > 0.0 {
                    self.grid_snap as f64
                } else {
                    self.edit.nudge
                };
                let k = base * if shift { 10.0 } else { 1.0 };
                self.nudge_sel(arrows[0] * k, arrows[1] * k);
            }
        }
        // While tuning, 3 lowers the bump height (Altium) instead of the 3D view.
        let tuning = self.tool == Tool::Tune && board2d;
        let (open_shortcut, fit, flip, esc, measure_key, toggle3d, cm_key, sch_key) = ctx
            .input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::COMMAND, egui::Key::O),
                    !typing && board2d && plain_key(i, egui::Key::F),
                    !typing && board2d && plain_key(i, egui::Key::B),
                    i.key_pressed(egui::Key::Escape),
                    !typing && board2d && plain_key(i, egui::Key::M),
                    !typing && !tuning && plain_key(i, egui::Key::Num3),
                    !typing && plain_key(i, egui::Key::C),
                    !typing && plain_key(i, egui::Key::S),
                )
            });
        // Allegro's function keys, in the Allegro look.
        self.allegro_keys(ctx);
        // Editing and routing keys.
        // Parts move in the 3D view as well, so undo works there.
        let in_3d = self.mode3d && !self.mode_sch && !self.mode_fp && !self.studio.home;
        if in_3d && !typing && self.moving.is_none() && self.router.active.is_none() {
            let (undo, redo) = ctx.input_mut(|i| {
                let both = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
                let redo = i.consume_key(both, egui::Key::Z)
                    || i.consume_key(egui::Modifiers::COMMAND, egui::Key::Y);
                (i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z), redo)
            });
            if redo {
                self.redo();
            } else if undo {
                self.undo();
            }
        }
        if board2d && self.scene.is_some() && !typing {
            let (cycle, smaller, larger, mode_key) = ctx.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::SHIFT, egui::Key::Space),
                    i.key_pressed(egui::Key::Comma),
                    i.key_pressed(egui::Key::Period),
                    i.consume_key(egui::Modifiers::SHIFT, egui::Key::R),
                )
            });
            if self.tool == Tool::Route {
                if mode_key {
                    self.router.mode = self.router.mode.next();
                    self.message =
                        Some((format!("Obstacles: {}", self.router.mode.label()), false));
                }
                if cycle {
                    self.router.corner = self.router.corner.next();
                    self.message =
                        Some((format!("Corners: {}", self.router.corner.label()), false));
                }
                if smaller || larger {
                    let k = if larger { 0.1 } else { -0.1 };
                    self.router.arc = (self.router.arc + k).clamp(0.1, 1.0);
                }
            }
            let (undo, redo, route_key, del, via_dn, via_up, back, enter, corner, unroute) = ctx
                .input_mut(|i| {
                    (
                        i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z),
                        i.consume_key(egui::Modifiers::COMMAND, egui::Key::Y)
                            || i.consume_key(
                                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                                egui::Key::Z,
                            ),
                        i.key_pressed(egui::Key::X),
                        i.key_pressed(egui::Key::Delete),
                        i.consume_key(egui::Modifiers::NONE, egui::Key::V),
                        i.consume_key(egui::Modifiers::SHIFT, egui::Key::V),
                        i.key_pressed(egui::Key::Backspace),
                        i.key_pressed(egui::Key::Enter),
                        i.key_pressed(egui::Key::Slash) || i.key_pressed(egui::Key::Space),
                        i.consume_key(egui::Modifiers::SHIFT, egui::Key::Delete),
                    )
                });
            let go = self.router.active.is_some()
                && self.tool == Tool::Route
                && ctx.input_mut(|i| plain_key(i, egui::Key::G));
            let lit = self.net_card.is_some() && !self.mode3d;
            if lit && ctx.input_mut(|i| plain_key(i, egui::Key::R)) {
                self.returns.on = !self.returns.on;
            }
            // With a net lit by Ctrl+click: where it has no plane.
            let g = lit && ctx.input_mut(|i| plain_key(i, egui::Key::G));
            let round = (g && self.returns.on).then(|| self.returns.go(self.studio.mm));
            if let Some(Some((at, words))) = round {
                self.focus = Some(Focus::Area(at.map(|v| v as f32)));
                self.message = Some((words, false));
            } else if g {
                let stop = self.net_card.as_mut().and_then(|c| c.1.go());
                self.message = Some(match stop {
                    Some((p, i, n)) => {
                        let scale = self.view.scale.max(2.0);
                        self.view.center_on([p[0] as f32, p[1] as f32], scale);
                        (format!("No plane next to it here ({i} of {n})"), false)
                    }
                    None => ("This net has no such gap to go to".into(), false),
                });
            }
            if undo && self.router.active.is_none() {
                self.undo();
            }
            if redo && self.router.active.is_none() {
                self.redo();
            }
            if ctx.input(|i| i.key_pressed(egui::Key::T) && !i.modifiers.shift) {
                self.set_tool(if self.tool == Tool::Tune {
                    Tool::Select
                } else {
                    Tool::Tune
                });
            }
            if corner && self.tool == Tool::Text {
                self.edit.rotation = (self.edit.rotation + 90.0).rem_euclid(360.0);
            }
            if corner && self.tool == Tool::Pad {
                self.drop.rotation = (self.drop.rotation + 90.0).rem_euclid(360.0);
            }
            if corner && self.tool == Tool::Tune {
                self.router.tune.flip = !self.router.tune.flip;
            }
            if self.tool == Tool::Tune {
                self.tune_keys(ctx);
            }
            if route_key {
                self.set_tool(if self.tool == Tool::Route {
                    Tool::Select
                } else {
                    Tool::Route
                });
            }
            if unroute {
                self.unroute_selected();
            } else if del && self.tool == Tool::Select {
                self.delete_picked();
            }
            if self.tool == Tool::Shape {
                if enter {
                    self.finish_shape();
                }
                if back {
                    self.shape.pts.pop();
                }
                if del && self.shape.pts.is_empty() {
                    if let (Some(r), Some(scene)) = (self.shape.picked, &self.scene) {
                        let e = trace_core::shape::delete(&scene.board, r);
                        let what = r.kind(&scene.board).label().to_lowercase();
                        self.apply_edits(&format!("Deleted a {what}"), e);
                    }
                }
            }
            if self.tool == Tool::Route {
                if corner {
                    self.router.flip = !self.router.flip;
                }
                if self.router.active.is_some() {
                    if via_dn || via_up {
                        self.place_via(via_up);
                    }
                    if back {
                        self.router.back();
                    }
                    if go {
                        self.take_ahead();
                    }
                    if enter {
                        let scene = self.scene.as_ref().unwrap();
                        if let Some(edits) = self.router.finish(&scene.board) {
                            self.apply_edits("Routed a track", edits);
                        }
                    }
                }
            }
        }
        if !typing && ctx.input(|i| i.key_pressed(egui::Key::I)) && self.scene.is_some() {
            self.imp.open = !self.imp.open;
        }
        if !typing
            && ctx.input(|i| i.key_pressed(egui::Key::D) && !i.modifiers.any())
            && self.scene.is_some()
        {
            self.drc.open = !self.drc.open;
        }
        if sch_key && !self.schem.is_empty() && !self.mode_fp {
            self.mode_sch = !self.mode_sch || self.scene.is_none();
            if self.mode_sch {
                self.mode3d = false;
            }
        }
        if cm_key && self.scene.is_some() {
            self.cm.open = !self.cm.open;
        }
        if toggle3d && self.scene.is_some() && !self.mode_fp {
            self.mode3d = !self.mode3d || self.mode_sch;
            self.mode_sch = false;
        }
        if self.scene.is_none() && !self.schem.is_empty() && !self.mode_fp {
            self.mode_sch = true;
        }
        if measure_key {
            self.set_tool(if self.tool == Tool::Measure {
                Tool::Select
            } else {
                Tool::Measure
            });
        }
        if open_shortcut {
            self.open_dialog();
        }
        if fit {
            self.needs_fit = true;
        }
        if flip {
            self.view.flip = !self.view.flip;
            self.needs_fit = true;
        }
        if esc {
            if self.router.active.is_some() {
                self.router.cancel();
            } else if self.tool == Tool::Route || self.tool == Tool::Tune {
                self.set_tool(Tool::Select);
            } else if self.bond_from.is_some() {
                self.bond_from = None;
            } else if self.tool == Tool::Step {
                if !self.steps.reset() && self.steps.picked.take().is_none() {
                    self.set_tool(Tool::Select);
                }
            } else if self.tool == Tool::Bond {
                self.set_tool(Tool::Select);
            } else if self.measure.is_some() {
                self.measure = None;
            } else if self.tool == Tool::Cut && self.cut.pinned {
                self.cut.pinned = false;
            } else if matches!(self.tool, Tool::Measure | Tool::Cut) {
                self.cut.clear();
                self.set_tool(Tool::Select);
            } else if self.tool == Tool::Dimension && !self.edit.dim.is_empty() {
                self.edit.dim.clear();
            } else if self.tool == Tool::Line && !self.lines.pts.is_empty() {
                self.lines.pts.clear();
            } else if self.tool == Tool::Shape && !self.shape.pts.is_empty() {
                self.shape.pts.clear();
            } else if self.tool == Tool::Shape && self.shape.picked.is_some() {
                self.shape.picked = None;
            } else if matches!(
                self.tool,
                Tool::Text | Tool::Dimension | Tool::Line | Tool::Shape | Tool::Via | Tool::Pad
            ) {
                self.set_tool(Tool::Select);
            } else {
                self.selected = None;
                self.marker = None;
                self.edit.sel.clear();
                self.edit.boxing = None;
                self.edit.dragging = None;
                self.box3d = false;
            }
        }

        egui::TopBottomPanel::top("menu").show(ctx, |ui| self.menu(ui, ctx));
        if self.scene.is_some() || !self.schem.is_empty() || !self.fped.is_empty() {
            egui::TopBottomPanel::top("tools").show(ctx, |ui| self.toolbar(ui));
        }
        let mut usual = false;
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal(|ui| {
                if let Some([x, y]) = self.cursor {
                    let (x, y, u) = if self.studio.mm {
                        (x * 0.0254, y * 0.0254, "mm")
                    } else {
                        (x, y, "mil")
                    };
                    let d = if self.studio.mm { 3 } else { 1 };
                    ui.label(
                        RichText::new(format!("X: {x:.d$} {u}   Y: {y:.d$} {u}"))
                            .monospace()
                            .weak(),
                    );
                }
                if ui
                    .small_button(if self.studio.mm { "mm" } else { "mil" })
                    .on_hover_text("Units (Q)")
                    .clicked()
                {
                    self.studio.mm = !self.studio.mm;
                }
                if let (Some(scene), false) = (
                    &self.scene,
                    self.mode_sch || self.mode_fp || self.studio.home,
                ) {
                    if let Some(l) = scene.layers.iter().find(|l| l.slot == self.active) {
                        let c = Color32::from_rgb(l.color[0], l.color[1], l.color[2]);
                        let (r, _) =
                            ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                        ui.painter().rect_filled(r, 2.0, c);
                        ui.label(RichText::new(&l.name).weak());
                    }
                }
                if self.mode_sch {
                    if let Some(h) = &self.schem.hover {
                        ui.label(RichText::new(h).strong());
                    }
                } else if let Some(text) = self.measure.and_then(|m| measure_text(m.a, m.b?)) {
                    ui.label(RichText::new(text).strong().color(MEASURE));
                } else if let Some(h) = &self.hover {
                    ui.label(RichText::new(h).strong());
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.menu_button(RichText::new("Panels").strong(), |ui| self.panels_menu(ui));
                    if let Some(scene) = &self.scene {
                        let off = self.imp.failing(&scene.board);
                        if off > 0
                            && ui
                                .link(
                                    RichText::new(format!("{off} pair nets off impedance"))
                                        .color(Color32::from_rgb(255, 180, 84)),
                                )
                                .clicked()
                        {
                            self.imp.open = true;
                        }
                        if self.drc.checking() {
                            ui.label(RichText::new("checking rules…").weak());
                        } else if self.drc.count() == Some(0) && self.drc.no_rules() {
                            let t = RichText::new("No clearance rule")
                                .color(Color32::from_rgb(255, 180, 84));
                            ui.menu_button(t, |ui| {
                                ui.label("Spacing is not checked on this board.");
                                if ui.button("Add the usual rules").clicked() {
                                    ui.close_menu();
                                    usual = true;
                                }
                                if ui.button("Edit the rules…").clicked() {
                                    ui.close_menu();
                                    self.rules_win.open_at(None);
                                }
                            });
                        } else if let Some(n) = self.drc.count() {
                            let (text, c) = if n == 0 {
                                (
                                    "No DRC violations".to_string(),
                                    Color32::from_rgb(96, 200, 120),
                                )
                            } else if n == 1 {
                                (
                                    "1 DRC violation".to_string(),
                                    Color32::from_rgb(240, 96, 96),
                                )
                            } else {
                                (
                                    format!("{n} DRC violations"),
                                    Color32::from_rgb(240, 96, 96),
                                )
                            };
                            if ui.link(RichText::new(text).color(c)).clicked() {
                                self.drc.open = true;
                            }
                        }
                        let failing = self.cm.failing(&scene.board);
                        if failing > 0
                            && ui
                                .link(
                                    RichText::new(format!("{failing} nets fail constraints"))
                                        .color(Color32::from_rgb(240, 96, 96)),
                                )
                                .clicked()
                        {
                            self.cm.open = true;
                        }
                    }
                    ui.label(
                        RichText::new(format!(
                            "zoom {:.0}%{}",
                            self.view.scale * 100.0,
                            if self.view.flip {
                                " · bottom view"
                            } else {
                                ""
                            }
                        ))
                        .weak(),
                    );
                    self.said(ui);
                });
            });
        });
        if usual {
            self.add_usual_rules();
        }
        self.show_docks(ctx);
        self.doc_tabs(ctx);
        if self.show_pairs
            && !self.mode_sch
            && !self.mode_fp
            && self
                .scene
                .as_ref()
                .is_some_and(|s| !s.board.diff_pairs.is_empty())
        {
            egui::TopBottomPanel::bottom("pairs")
                .resizable(true)
                .default_height(220.0)
                .show(ctx, |ui| self.pairs_panel(ui));
        }
        if self.panel.open && !self.mode_sch && !self.mode_fp {
            let size = self.scene.as_ref().and_then(|s| {
                let o = &s.board.geometry.outline;
                (o.len() >= 3).then(|| {
                    let xs = o.iter().map(|p| p.x.mm());
                    let ys = o.iter().map(|p| p.y.mm());
                    let (x0, x1) = xs.fold((f64::MAX, f64::MIN), |a, v| (a.0.min(v), a.1.max(v)));
                    let (y0, y1) = ys.fold((f64::MAX, f64::MIN), |a, v| (a.0.min(v), a.1.max(v)));
                    [x1 - x0, y1 - y0]
                })
            });
            if let Some(spec) = self.panel.show(ctx, size) {
                self.make_panel(&spec);
            }
        }
        if self.fab.open && !self.mode_sch && !self.mode_fp {
            if let Some(scene) = &self.scene {
                let stem = scene
                    .path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "board".into());
                if let Some(m) = self.fab.show(ctx, &scene.board, &stem) {
                    self.message = Some(m);
                }
            }
        }
        if !self.mode_sch && !self.mode_fp {
            let hit = match &self.scene {
                Some(scene) if self.drc.open || self.drc.dialog => {
                    let lengths = if self.drc.open {
                        self.cm.failures(&scene.board)
                    } else {
                        Vec::new()
                    };
                    let stem = scene
                        .path
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "board".into());
                    let report = Some(PathBuf::from(format!("{stem} - DRC.html")));
                    self.drc.show(ctx, &scene.board, &lengths, report)
                }
                _ => None,
            };
            match hit {
                Some(drc::Pick::Violation(i)) => self.show_violation(i),
                Some(drc::Pick::Net(n)) => {
                    self.mode3d = false;
                    self.select_net(n, true);
                }
                None => {}
            }
        }
        let board2d = self.scene.is_some()
            && !self.mode3d
            && !self.mode_sch
            && !self.mode_fp
            && !self.studio.home;
        if board2d {
            egui::TopBottomPanel::bottom("layer_tabs")
                .frame(
                    egui::Frame::none()
                        .fill(Color32::from_rgb(22, 24, 29))
                        .inner_margin(egui::Margin::symmetric(6.0, 3.0)),
                )
                .show(ctx, |ui| self.layer_tabs(ui));
        }
        // The PCB side is Allegro's: Options, Find and Visibility on the
        // right, put there once a session (closing them keeps them closed).
        if board2d && self.studio.allegro && !self.allegro_docked {
            self.allegro_docked = true;
            for p in [
                studio::Pane::Visibility,
                studio::Pane::Find,
                studio::Pane::Options,
            ] {
                self.studio.show(p);
            }
        }
        if board2d {
            self.color_dialog(ctx);
            if let Some(pts) = self.stroke_done.take() {
                self.do_stroke(&pts);
            }
        }
        if board2d && self.studio.allegro {
            egui::TopBottomPanel::bottom("command_line")
                .frame(
                    egui::Frame::none()
                        .fill(Color32::from_rgb(12, 12, 12))
                        .inner_margin(egui::Margin::symmetric(6.0, 3.0)),
                )
                .show(ctx, |ui| self.command_line(ui));
        }
        self.search_window(ctx);
        if board2d {
            let step = ctx.input_mut(|i| {
                // With Shift first: a plain key also answers to it.
                if i.consume_key(egui::Modifiers::SHIFT, egui::Key::F8) {
                    Some(true)
                } else if i.consume_key(egui::Modifiers::NONE, egui::Key::F8) {
                    Some(false)
                } else {
                    None
                }
            });
            if let Some(back) = step {
                self.walk_step(back);
            }
            self.walk_window(ctx);
        }
        if board2d && self.studio.allegro {
            egui::TopBottomPanel::top("mode_strip")
                .frame(
                    egui::Frame::none()
                        .fill(Color32::from_rgb(30, 33, 39))
                        .inner_margin(egui::Margin::symmetric(8.0, 4.0)),
                )
                .show(ctx, |ui| self.mode_strip(ui));
        }
        let canvas_fill = if board2d && self.studio.allegro {
            allegro::CANVAS
        } else {
            Color32::from_rgb(15, 17, 21)
        };
        egui::CentralPanel::default().frame(egui::Frame::none().fill(canvas_fill)).show(ctx, |ui| {
            if self.studio.home {
                self.home_page(ui);
                return;
            }
            if self.mode_fp {
                let pick = self.fped.show(ui);
                self.footprint_pick(pick);
                return;
            }
            if self.mode_sch && !self.schem.is_empty() {
                let pick = self.schem.show(ui, self.selected, self.scene.as_ref());
                match pick {
                    Some(schview::Pick::BoardNet(n)) => {
                        self.selected = Some(n);
                        self.marker = None;
                        self.message = None;
                    }
                    Some(schview::Pick::Part(d)) => {
                        self.select_part(&d, true);
                    }
                    Some(schview::Pick::Eco(edits)) => {
                        self.apply_edits("Updated the board from the schematic", edits);
                        if let Some(s) = &mut self.scene {
                            s.from_sheets = true;
                        }
                        self.drc.invalidate();
                        self.go_board();
                        self.mode3d = false;
                        self.needs_fit = true;
                    }
                    Some(schview::Pick::Message(text, error)) => {
                        self.message = Some((text, error));
                    }
                    None => {}
                }
                return;
            }
            if self.scene.is_none() {
                ui.centered_and_justified(|ui| {
                    ui.label(RichText::new("Open a board or schematic with File → Open…, or drop a .PcbDoc, .brd, .SchDoc or .PrjPcb file here.").size(16.0).weak());
                });
                return;
            }
            if self.mode3d {
                self.show_3d(ui);
            } else if let Some(with) = self.split.with {
                self.show_split(ui, with);
            } else {
                let back = self.peek_layer(ui.ctx());
                canvas::show(self, ui);
                if let Some((active, shown)) = back {
                    self.active = active;
                    if let Some(s) = &mut self.scene {
                        (s.layers.iter_mut().zip(shown)).for_each(|(l, v)| l.visible = v);
                    }
                }
                self.quick_bar(ui.ctx());
            }
        });
        if self.scene.is_some()
            && !self.mode3d
            && !self.mode_sch
            && !self.mode_fp
            && !self.studio.home
        {
            self.active_bar(ctx);
        }
        self.keys_window(ctx);
        self.similar_window(ctx);
        let pick = match &self.scene {
            Some(scene) => self
                .cm
                .show(ctx, &scene.board)
                .or(self.imp.show(ctx, &scene.board)),
            None => None,
        };
        if let Some(n) = pick {
            self.mode3d = false;
            self.select_net(n, true);
        }
        if let Some(scene) = &self.scene {
            self.sim
                .show(ctx, &scene.board, self.imp.stackup(), self.selected);
            self.power.show(ctx, &scene.board, self.selected);
            self.pdn.show(ctx, &scene.board, self.selected);
            self.thermal.show(ctx, &scene.board, self.selected);
            self.bus_sim.show(ctx, &scene.board);
            self.via.show(ctx, &scene.board, self.imp.stackup());
            self.pairs.show(ctx, &scene.board, self.imp.stackup());
        }
        // The antenna designer and the 3D model window need no board.
        self.antenna.show(ctx);
        self.antenna.show_fields(ctx);
        if let Some((m, title, f, ff, g)) = self.antenna.take_3d() {
            self.model3d.set_model(m, &title, f);
            self.model3d.set_pattern(ff);
            if let Some(g) = g {
                self.model3d.set_fields(&g);
            }
        }
        self.launch.show(ctx);
        if let Some((m, title, f)) = self.launch.take_3d() {
            self.model3d.set_model(m, &title, f);
            self.model3d.whole();
        }
        self.filter.show(ctx, self.scene.as_ref().map(|s| &s.board));
        if std::mem::take(&mut self.filter.reflectionless) {
            self.coupler.open_spec("filter");
        }
        if let Some((m, title, f)) = self.filter.take_3d() {
            self.model3d.set_model(m, &title, f);
        }
        self.divider.show(ctx);
        if let Some((m, title, f)) = self.divider.take_3d() {
            self.model3d.set_model(m, &title, f);
        }
        self.horn.show(ctx);
        if let Some((m, title, f)) = self.horn.take_3d() {
            self.model3d.set_model(m, &title, f);
        }
        self.mux.show(ctx);
        if let Some((m, title, f)) = self.mux.take_3d() {
            self.model3d.set_model(m, &title, f);
        }
        self.lpda.show(ctx);
        if let Some((m, title, f)) = self.lpda.take_3d() {
            self.model3d.set_model(m, &title, f);
        }
        self.coupler.show(ctx);
        if let Some((m, title, f)) = self.coupler.take_3d() {
            self.model3d.set_model(m, &title, f);
        }
        if let Some(clip) = self.filter.take_clip() {
            self.edit.clip = Some(clip);
            self.paste_clip();
        }
        self.padopt.show(ctx, self.generation);
        if let Some((m, title, f)) = self.padopt.take_3d() {
            self.model3d.set_model(m, &title, f);
        }
        if let Some((label, edits)) = self.padopt.take_apply() {
            self.apply_edits(&label, edits);
        }
        self.model3d.show(ctx);
        // The Smith chart needs no board (Touchstone files alone).
        let via_curve = self.via.smith_curve();
        self.smith.show(ctx, via_curve);
        self.matching.show(ctx);
        self.eyes.show(ctx);
        self.rfckt.show(ctx);
        self.amp.show(ctx);
        self.pull.show(ctx);
        let own = self.scene.as_ref().map(|s| &s.board);
        self.viafield.show(ctx, own, self.imp.stackup());
        if let Some((m, c, f)) = self.pins.show(ctx) {
            let start = c.mesh(&m, f);
            self.model3d.set_model(m, "Pin-field connector", f);
            self.model3d.set_start(start);
        }
        if let Some((m, f)) = self.wafers.show(ctx) {
            self.model3d
                .set_model(m, "Right-angle backplane connector", f);
        }
        if let Some(v) = self.wafers.take_delays() {
            self.pindelay.offer(v);
        }
        let own = self.scene.as_ref().map(|s| &s.board);
        self.pindelay.show(ctx, own, self.generation);
        if let Some((label, edits)) = self.pindelay.take_apply() {
            self.apply_edits(&label, edits);
        }
        // Results that go on the board.
        if let Some(o) = self.emi.overlay.take() {
            self.overlays.set("emi", o);
        }
        if let Some(o) = self.thermal.overlay.take() {
            self.overlays.set("thermal", o);
        }
        if let Some(o) = self.bus_sim.overlay.take() {
            self.overlays.set("bus", o);
        }
        let emi_act = match &self.scene {
            Some(scene) => self.emi.show(ctx, &scene.board),
            None => None,
        };
        if let Some((net, at, text)) = emi_act {
            let p = [at[0] as f32, at[1] as f32];
            if let Some(n) = net {
                self.select_net(n, false);
            }
            self.focus = Some(Focus::Point(p, 3.0));
            self.needs_fit = false;
            self.marker = Some(p);
            self.message = Some((text, false));
        }
        let z_act = match &self.scene {
            Some(scene) => self.zcheck.show(ctx, &scene.board, self.imp.stackup()),
            None => None,
        };
        match z_act {
            Some(zwin::ZAct::Show(net, at, text)) => {
                let p = [at[0] as f32, at[1] as f32];
                self.select_net(net, false);
                self.focus = Some(Focus::Point(p, 3.0));
                self.needs_fit = false;
                self.marker = Some(p);
                self.message = Some((text, false));
            }
            Some(zwin::ZAct::Via(setup, target)) => {
                if let Some(scene) = &self.scene {
                    self.via.load(&scene.board, setup, target);
                }
            }
            None => {}
        }
        let rf_act = match &self.scene {
            Some(scene) => self.rf.show(ctx, &scene.board, self.imp.stackup()),
            None => None,
        };
        match rf_act {
            Some(rfwin::RfAct::Show(net, at, text)) => {
                let p = [at[0] as f32, at[1] as f32];
                if let Some(n) = net {
                    self.select_net(n, false);
                }
                self.focus = Some(Focus::Point(p, 3.0));
                self.needs_fit = false;
                self.marker = Some(p);
                self.message = Some((text, false));
            }
            Some(rfwin::RfAct::Open {
                from,
                to,
                band,
                load,
            }) => {
                self.pathloss.load_path(from, to, band, load);
            }
            None => {}
        }
        let shown = match &self.scene {
            Some(scene) => self
                .pathloss
                .show(ctx, &scene.board, self.imp.stackup(), self.selected),
            None => None,
        };
        let compared = match &self.scene {
            Some(scene) => self.compare.show(
                ctx,
                &scene.board,
                &scene
                    .path
                    .file_name()
                    .map_or(String::new(), |n| n.to_string_lossy().to_string()),
            ),
            None => None,
        };
        if let Some((name, board)) = self.compare.onto.take() {
            self.since.from(&board, &name);
            self.since.on = true;
            self.go_board();
            self.mode3d = false;
        }
        if let Some((at, text)) = shown.or(compared) {
            let p = [at[0] as f32, at[1] as f32];
            self.focus = Some(Focus::Point(p, 3.0));
            self.needs_fit = false;
            self.marker = Some(p);
            self.message = Some((text, false));
        }
        let drawn = (self.scene.as_ref()).and_then(|s| self.dxf.show(ctx, &s.board));
        match drawn {
            Some((why, e)) if e.is_empty() => self.message = Some((why, true)),
            Some((label, e)) => {
                self.show_slots
                    .extend(self.dxf.drawn_on().map(|l| linetool::slot_of(&l)));
                let shaped = self.dxf.drawn_on().is_none();
                self.apply_edits(&label, e);
                self.needs_fit |= shaped;
                self.show_wanted();
            }
            None => {}
        }
        let placed = self
            .scene
            .as_ref()
            .and_then(|scene| self.stitch.show(ctx, &scene.board, self.selected));
        if let Some((label, edits)) = placed {
            self.apply_edits(&label, edits);
        }
        let tidied = self
            .scene
            .as_ref()
            .and_then(|scene| self.tidy.show(ctx, &scene.board, self.selected));
        if let Some((label, edits)) = tidied {
            self.apply_edits(&label, edits);
        }
        if self.labels.open {
            let laid = self
                .scene
                .as_ref()
                .and_then(|scene| self.labels.show(ctx, &scene.board, &self.edit.sel.parts));
            if let Some((label, edits)) = laid {
                self.sel_edit(label, edits);
            }
        }
        let bommed = self
            .scene
            .as_ref()
            .and_then(|scene| self.bom.show(ctx, &scene.board));
        if let Some(bomwin::BomAct::Select(parts, first)) = bommed {
            self.edit.sel.clear();
            self.edit.sel.parts = parts.into_iter().collect();
            self.select_part(&first, true);
        }
        if let Some(a) = self.schem.symedit.window(ctx) {
            let scene = self.scene.as_ref();
            self.schem.symbol_act(a, scene);
        }
        let ruled = self
            .scene
            .as_ref()
            .and_then(|scene| self.rules_win.show(ctx, &scene.board));
        match ruled {
            Some(rulewin::RulesAct::Edit(label, edits)) => {
                self.apply_edits(&label, edits);
                self.drc.invalidate();
            }
            Some(rulewin::RulesAct::Select(sel, text)) => {
                self.edit.sel = sel;
                self.message = Some((text, false));
            }
            None => {}
        }
        let mm = self.studio.mm;
        let solid = self.mode3d;
        let stepped = match (&self.scene, self.tool) {
            (Some(s), Tool::Step) if !self.mode_sch && !self.mode_fp && !self.studio.home => {
                (self.steps).card(ctx, &s.board, s.stamp, mm, solid)
            }
            _ => None,
        };
        match stepped {
            Some(steptool::StepAct::Edit(label, edits)) => self.apply_edits(&label, edits),
            Some(steptool::StepAct::Show(at, text)) => {
                let p = [at[0] as f32, at[1] as f32];
                self.mode3d = false;
                self.focus = Some(Focus::Point(p, 3.0));
                self.needs_fit = false;
                self.marker = Some(p);
                self.message = Some((text, false));
            }
            Some(steptool::StepAct::Solid(on)) => self.mode3d = on,
            None => {}
        }
        let flexed = self
            .scene
            .as_ref()
            .and_then(|scene| self.flex.show(ctx, &scene.board));
        match flexed {
            Some(flexwin::FlexAct::Edit(label, edits)) => self.apply_edits(&label, edits),
            Some(flexwin::FlexAct::Show(at, text)) => {
                let p = [at[0] as f32, at[1] as f32];
                self.focus = Some(Focus::Point(p, 3.0));
                self.needs_fit = false;
                self.marker = Some(p);
                self.message = Some((text, false));
            }
            None => {}
        }
        let mech = self
            .scene
            .as_ref()
            .and_then(|scene| self.mech.show(ctx, &scene.board));
        match mech {
            Some(mechwin::MechAct::Edit(label, edits)) => self.apply_edits(&label, edits),
            Some(mechwin::MechAct::Show(at, text)) => {
                let p = [at[0] as f32, at[1] as f32];
                self.focus = Some(Focus::Point(p, 3.0));
                self.needs_fit = false;
                self.marker = Some(p);
                self.message = Some((text, false));
            }
            None => {}
        }
        let polys = self
            .scene
            .as_ref()
            .and_then(|scene| self.polys.show(ctx, &scene.board));
        match polys {
            Some(polywin::PolyAct::Edit(label, edits)) => self.apply_edits(&label, edits),
            Some(polywin::PolyAct::Show(b)) => {
                self.focus = Some(Focus::Area(b));
                self.needs_fit = false;
            }
            None => {}
        }
        if let Some(mbwin::MbAct::Open(p)) = self.multi.show(ctx) {
            self.load_board(p);
        }
        let snip = self
            .scene
            .as_ref()
            .and_then(|scene| self.snips.show(ctx, &scene.board, &self.edit.sel));
        if let Some(clip) = snip {
            self.edit.clip = Some(clip);
            self.paste_clip();
        }
        let job = self
            .scene
            .as_ref()
            .and_then(|scene| self.jobs.show(ctx, &scene.board));
        match job {
            Some(jobwin::JobAct::Keep(j)) => {
                if let Some(scene) = self.scene.as_ref() {
                    let before = scene.board.output_job.clone().map(Box::new);
                    self.apply_edits(
                        "Saved the Output Job",
                        vec![trace_core::edit::Edit::OutputJob {
                            before,
                            after: Some(Box::new(j)),
                        }],
                    );
                }
            }
            Some(jobwin::JobAct::Run(j)) => self.run_output_job(&j),
            None => {}
        }
        let tested = self
            .scene
            .as_ref()
            .and_then(|scene| self.tests.show(ctx, &scene.board));
        match tested {
            Some(testwin::TestAct::Edit(label, edits)) => self.apply_edits(&label, edits),
            Some(testwin::TestAct::ShowNet(n)) => self.select_net(n, true),
            Some(testwin::TestAct::Report(csv)) => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("CSV", &["csv"])
                    .set_file_name("testpoints.csv")
                    .save_file()
                {
                    self.message = Some(match std::fs::write(&path, csv) {
                        Ok(()) => (format!("Saved {}", path.display()), false),
                        Err(e) => (format!("Could not save: {e}"), true),
                    });
                }
            }
            None => {}
        }
        let sel_parts: Vec<usize> = self.edit.sel.parts.iter().copied().collect();
        let reused = self
            .scene
            .as_ref()
            .and_then(|scene| self.reuse.show(ctx, &scene.board, &sel_parts));
        if let Some((label, edits)) = reused {
            self.apply_edits(&label, edits);
        }
        let auto_act = match &self.scene {
            Some(scene) => self.autoroute.show(ctx, &scene.board, self.selected),
            None => None,
        };
        match auto_act {
            Some(autowin::AutoAct::Edit(label, edits)) => self.apply_edits(&label, edits),
            Some(autowin::AutoAct::ShowNet(n)) => self.select_net(n, true),
            None => {}
        }
        let shown = match &self.scene {
            Some(scene) => {
                let stamp = scene.stamp;
                self.clear3d
                    .show(ctx, &scene.board, &mut self.view3d, stamp)
            }
            None => None,
        };
        if let Some(clearwin::ShowParts(parts, at, text)) = shown {
            let p = [(at[0] / 0.0254) as f32, (at[1] / 0.0254) as f32];
            self.edit.sel = Default::default();
            self.edit.sel.parts.extend(parts);
            self.focus = Some(Focus::Point(p, 3.0));
            self.needs_fit = false;
            self.marker = Some(p);
            self.selected = None;
            self.message = Some((text, false));
        }
        let go = (self.scene.as_ref()).and_then(|scene| {
            let mm = self.studio.mm;
            (self.returnlist).show(ctx, scene, &self.returns, mm)
        });
        match go {
            Some(returnlist::Ask::Go(net, area, words)) => {
                self.go_board();
                self.mode3d = false;
                self.returns.on = true;
                self.selected = Some(net);
                self.whole_net = Some(net);
                self.marker = None;
                self.focus = Some(Focus::Area(area.map(|v| v as f32)));
                self.needs_fit = false;
                self.message = Some((words, false));
            }
            Some(returnlist::Ask::Vias(label, placed)) => {
                let edits = (self.scene.as_ref()).map(|s| placed.edits(&s.board));
                self.apply_edits(&label, edits.unwrap_or_default());
            }
            None => {}
        }
        let var_act = self
            .scene
            .as_ref()
            .and_then(|scene| self.variants.show(ctx, &scene.board, &sel_parts));
        if let (Some(a), Some(scene)) = (var_act, self.scene.as_mut()) {
            let msg = a.apply(&mut scene.board);
            self.dirty = true;
            self.generation += 1;
            self.view3d.rebuild();
            if !msg.is_empty() {
                self.message = Some((msg, false));
            }
        }
        let fanned = self
            .scene
            .as_ref()
            .and_then(|scene| self.fan.show(ctx, &scene.board, &sel_parts));
        if let Some((label, edits)) = fanned {
            self.apply_edits(&label, edits);
        }
        let single = (self.edit.sel.parts.len() == 1)
            .then(|| self.edit.sel.parts.iter().next().copied())
            .flatten();
        let sheets_open = !self.schem.slots.is_empty();
        let schem = &self.schem;
        let swap_act = self.scene.as_ref().and_then(|scene| {
            self.swap
                .show(ctx, &scene.board, single, &|d| schem.gates(d), sheets_open)
        });
        if let Some(a) = swap_act {
            self.do_swap(a);
        }
        let shaped = match (&self.scene, self.tool) {
            (Some(scene), Tool::Shape) => self.shape.window(ctx, &scene.board),
            _ => None,
        };
        if let Some((label, edits)) = shaped {
            if edits.is_empty() {
                self.message = Some((label, true));
            } else {
                self.apply_edits(&label, edits);
            }
        }
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.keeper.end();
        if let Some(gl) = gl {
            self.view3d.destroy(gl);
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        let list: Vec<String> = self
            .recent
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        storage.set_string(RECENT_KEY, list.join("\n"));
        storage.set_string(bomwin::STORE_KEY, self.bom.mouser_key.clone());
        storage.set_string(cm::STORE_KEY, self.cm.to_store());
        storage.set_string(imp::STORE_KEY, self.imp.to_store());
        storage.set_string(symlib::STORE_KEY, self.schem.libs.to_store());
        storage.set_string(studio::STORE_KEY, self.studio.to_store());
        self.note_shown();
        storage.set_string(shown::STORE_KEY, self.shown.to_store());
        storage.set_string(airlines::STORE_KEY, self.air.which.label().into());
    }
}

/// `key` pressed with no Ctrl, Shift or Alt held at the time. Judged from
/// the key event itself, since the modifiers may already be up again by the
/// time the frame reads them.
fn plain_key(i: &egui::InputState, key: egui::Key) -> bool {
    i.events.iter().any(|e| {
        matches!(e, egui::Event::Key { key: k, pressed: true, modifiers, .. }
            if *k == key && !modifiers.command && !modifiers.ctrl && !modifiers.shift && !modifiers.alt)
    })
}

/// The single-file board exports in the File menu.
#[derive(Clone, Copy)]
enum ExportKind {
    FabDrawing,
    Ipc2581,
    Step,
    Dxf,
}
