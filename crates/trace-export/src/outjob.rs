//! Runs an Output Job (`trace_core::outjob`): every output it has on, each
//! into its own sub-folder, for the job's variant.

use crate::fab::{self, DrillUnits, FabFile, FabOptions};
use crate::{Paper, PartModel, StepOptions};
use trace_core::outjob::{OutputJob, OutputKind};
use trace_core::Board;

/// A file the job made, its path relative to the job's folder.
#[derive(Clone, Debug)]
pub struct JobFile {
    pub path: String,
    pub data: Vec<u8>,
}

/// What one output made, or why it could not.
#[derive(Clone, Debug)]
pub struct JobLine {
    pub label: &'static str,
    pub files: usize,
    pub bytes: usize,
    pub error: Option<String>,
}

/// The files and a line per output that ran.
#[derive(Clone, Debug, Default)]
pub struct JobRun {
    pub files: Vec<JobFile>,
    pub lines: Vec<JobLine>,
}

impl JobRun {
    pub fn summary(&self) -> String {
        let bad = self.lines.iter().filter(|l| l.error.is_some()).count();
        let mut s = format!(
            "{} outputs, {} files, {} KB",
            self.lines.len(),
            self.files.len(),
            self.files
                .iter()
                .map(|f| f.data.len())
                .sum::<usize>()
                .div_ceil(1024)
        );
        if bad > 0 {
            s.push_str(&format!(", {bad} failed"));
        }
        s
    }
}

/// Is this fab file a Gerber layer (not drill, netlist or a report)?
fn gerber(name: &str) -> bool {
    !(name.ends_with(".DRL") || name.ends_with(".ipc") || name.ends_with(".csv"))
}

/// Runs `job` on `board`, its files named from `stem`; `models` are the
/// meshes of the board's 3D models for STEP (may be empty).
pub fn run_job(job: &OutputJob, board: &Board, stem: &str, models: &[Option<PartModel>]) -> JobRun {
    let mut run = JobRun::default();
    let mut b = board.clone();
    if let Some(v) = &job.variant {
        match board.variants.iter().position(|x| &x.name == v) {
            Some(i) => b.variant = Some(i),
            None => run.lines.push(JobLine {
                label: "Variant",
                files: 0,
                bytes: 0,
                error: Some(format!("no variant named {v}; the board as designed")),
            }),
        }
    }
    let base = FabOptions::from_board(&b);
    // The fab set is made once for the outputs drawn from it.
    let mut fab_set: Option<(bool, DrillUnits, bool, Vec<FabFile>)> = None;
    let mut fab = |x2: bool, units: DrillUnits, merge: bool| -> Vec<FabFile> {
        if let Some((a, u, m, f)) = &fab_set {
            if (*a, *u, *m) == (x2, units, merge) {
                return f.clone();
            }
        }
        let o = FabOptions {
            gerber_x2: x2,
            drill_units: units,
            drill_merge: merge,
            ..base.clone()
        };
        let f = fab::fab_files(&b, stem, &o);
        fab_set = Some((x2, units, merge, f.clone()));
        f
    };
    for out in job.outputs.iter().filter(|o| o.enabled) {
        let made: Result<Vec<(String, Vec<u8>)>, String> = match &out.kind {
            OutputKind::Gerber { x2 } => Ok(fab(*x2, base.drill_units, base.drill_merge)
                .into_iter()
                .filter(|f| gerber(&f.name))
                .map(|f| (f.name, f.data))
                .collect()),
            OutputKind::Drill { inch, merge } => {
                let u = if *inch {
                    DrillUnits::Inch
                } else {
                    DrillUnits::Metric
                };
                Ok(fab(base.gerber_x2, u, *merge)
                    .into_iter()
                    .filter(|f| f.name.ends_with(".DRL"))
                    .map(|f| (f.name, f.data))
                    .collect())
            }
            OutputKind::Ipc356
            | OutputKind::Bom
            | OutputKind::PickPlace
            | OutputKind::Testpoints => {
                let end = match &out.kind {
                    OutputKind::Ipc356 => ".ipc",
                    OutputKind::Bom => "-BOM.csv",
                    OutputKind::PickPlace => "-PickPlace.csv",
                    _ => "-Testpoints.csv",
                };
                let f: Vec<_> = fab(base.gerber_x2, base.drill_units, base.drill_merge)
                    .into_iter()
                    .filter(|f| f.name.ends_with(end))
                    .map(|f| (f.name, f.data))
                    .collect();
                Ok(f)
            }
            OutputKind::Odb => crate::to_odb(&b, stem, &base)
                .map(|d| vec![(format!("{stem}-odb.tgz"), d)])
                .map_err(|e| e.to_string()),
            OutputKind::Ipc2581 => {
                let (t, _) = crate::to_ipc2581(&b, stem);
                Ok(vec![(format!("{stem}-IPC2581.xml"), t.into_bytes())])
            }
            OutputKind::Step { models: m, vias } => {
                let o = StepOptions {
                    vias: *vias,
                    models: *m,
                    ..Default::default()
                };
                crate::to_step_with(&b, stem, &o, models)
                    .map(|(t, _)| vec![(format!("{stem}.step"), t.into_bytes())])
            }
            OutputKind::AssemblyPdf { a4 } => {
                let p = if *a4 { Paper::A4 } else { Paper::A3 };
                Ok(vec![(
                    format!("{stem}-Assembly.pdf"),
                    crate::assembly_pdf(&b, stem, p),
                )])
            }
            OutputKind::FabDrawingPdf { a4 } => {
                let p = if *a4 { Paper::A4 } else { Paper::A3 };
                Ok(vec![(
                    format!("{stem}-Fab.pdf"),
                    crate::fab_drawing_pdf(&b, stem, p),
                )])
            }
            OutputKind::Dxf => {
                let (t, _) = crate::to_dxf(&b);
                Ok(vec![(format!("{stem}.dxf"), t.into_bytes())])
            }
        };
        let label = out.kind.label();
        match made {
            Ok(files) => {
                run.lines.push(JobLine {
                    label,
                    files: files.len(),
                    bytes: files.iter().map(|f| f.1.len()).sum(),
                    error: None,
                });
                let dir = out.folder.trim_matches(['/', '\\']);
                for (name, data) in files {
                    let path = if dir.is_empty() {
                        name
                    } else {
                        format!("{dir}/{name}")
                    };
                    run.files.push(JobFile { path, data });
                }
            }
            Err(e) => run.lines.push(JobLine {
                label,
                files: 0,
                bytes: 0,
                error: Some(e),
            }),
        }
    }
    if job.zip && !run.files.is_empty() {
        let set: Vec<FabFile> = run
            .files
            .iter()
            .map(|f| FabFile {
                name: f.path.clone(),
                data: f.data.clone(),
            })
            .collect();
        match fab::fab_zip(&set) {
            Ok(z) => run.files.push(JobFile {
                path: format!("{}.zip", safe(&job.name)),
                data: z,
            }),
            Err(e) => run.lines.push(JobLine {
                label: "Zip",
                files: 0,
                bytes: 0,
                error: Some(e.to_string()),
            }),
        }
    }
    run
}

/// A job name fit for a file name.
fn safe(s: &str) -> String {
    let t: String = s
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || "-_ .".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    if t.trim().is_empty() {
        "Outputs".into()
    } else {
        t.trim().to_string()
    }
}

/// Writes the run's files under `dir` (made as needed).
pub fn write_job(run: &JobRun, dir: &std::path::Path) -> std::io::Result<()> {
    for f in &run.files {
        let p = dir.join(&f.path);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(p, &f.data)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use trace_core::outjob::Output;
    use trace_core::*;

    fn board() -> Board {
        let mut b = Board::default();
        b.geometry.outline = vec![
            Point::mil(0.0, 0.0),
            Point::mil(2000.0, 0.0),
            Point::mil(2000.0, 1000.0),
            Point::mil(0.0, 1000.0),
        ];
        b.components.push(Component {
            designator: "R1".into(),
            footprint: "0603".into(),
            library_ref: None,
            x: Length::from_mil(500.0),
            y: Length::from_mil(500.0),
            rotation_deg: 0.0,
            side: Side::Top,
            sheet: None,
            params: Default::default(),
            locked: false,
        });
        for x in [470.0, 530.0] {
            b.geometry.pads.push(Pad {
                layer: LayerRef::Copper(0),
                net: None,
                component: Some(0),
                name: "1".into(),
                at: Point::mil(x, 500.0),
                size_x: Length::from_mil(30.0),
                size_y: Length::from_mil(30.0),
                hole: Length::from_mil(if x > 500.0 { 20.0 } else { 0.0 }),
                shape: PadShape::Rect,
                rotation_deg: 0.0,
                outline: Vec::new(),
                stack: Vec::new(),
                fab: Default::default(),
            });
        }
        b
    }

    #[test]
    fn the_default_job_makes_every_output_in_its_folder() {
        let job = OutputJob::default();
        let run = run_job(&job, &board(), "b", &[]);
        let bad: Vec<_> = run
            .lines
            .iter()
            .filter_map(|l| l.error.as_ref().map(|e| (l.label, e.clone())))
            .collect();
        assert!(bad.is_empty(), "{bad:?}");
        // No test points: the list is left out.
        assert!(run
            .lines
            .iter()
            .any(|l| l.label == "Test points" && l.files == 0));
        let has = |p: &str| run.files.iter().any(|f| f.path == p);
        assert!(has("Fabrication/b.GTL"));
        assert!(has("Fabrication/b.ipc"));
        assert!(has("Fabrication/b-Fab.pdf"));
        assert!(has("Assembly/b-BOM.csv"));
        assert!(has("Assembly/b-PickPlace.csv"));
        assert!(has("Assembly/b-Assembly.pdf"));
        assert!(has("CAM/b-odb.tgz"));
        assert!(has("CAM/b-IPC2581.xml"));
        assert!(has("Mechanical/b.step"));
        assert!(has("Mechanical/b.dxf"));
        assert!(run
            .files
            .iter()
            .any(|f| f.path.starts_with("Fabrication/b-") && f.path.ends_with(".DRL")));
        // Gerber holds no drill or reports; no file twice.
        let mut paths: Vec<_> = run.files.iter().map(|f| f.path.clone()).collect();
        let n = paths.len();
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), n);
    }

    #[test]
    fn outputs_off_and_a_zip() {
        let job = OutputJob {
            name: "Fab set".into(),
            folder: String::new(),
            variant: Some("none".into()),
            zip: true,
            outputs: vec![
                Output {
                    kind: OutputKind::Drill {
                        inch: true,
                        merge: true,
                    },
                    enabled: true,
                    folder: "NC".into(),
                },
                Output {
                    kind: OutputKind::Bom,
                    enabled: false,
                    folder: String::new(),
                },
            ],
        };
        let run = run_job(&job, &board(), "b", &[]);
        assert!(run
            .files
            .iter()
            .all(|f| f.path.starts_with("NC/") || f.path == "Fab set.zip"));
        let drl = run.files.iter().find(|f| f.path.ends_with(".DRL")).unwrap();
        assert!(String::from_utf8_lossy(&drl.data).contains("INCH"));
        // The variant is missing: said so, and the board is made as is.
        assert!(run
            .lines
            .iter()
            .any(|l| l.label == "Variant" && l.error.is_some()));
        assert_eq!(run.lines.len(), 2);
    }
}
