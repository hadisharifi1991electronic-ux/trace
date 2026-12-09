//! Output Job (Altium's OutJob): a saved set of outputs made in one go,
//! each into its own folder. Saved with the board, or alone as a
//! `.traceoutjob` (JSON). Running it is `trace_export::run_job`.

use serde::{Deserialize, Serialize};

fn yes() -> bool {
    true
}

fn is_true(b: &bool) -> bool {
    *b
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// A set of outputs, written under `folder` (beside the board when
/// relative), for assembly variant `variant` (by name; none is the board
/// as designed).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutputJob {
    pub name: String,
    #[serde(default)]
    pub folder: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    /// Put the files in one zip (`<folder>/<job name>.zip`) as well.
    #[serde(default, skip_serializing_if = "is_false")]
    pub zip: bool,
    pub outputs: Vec<Output>,
}

/// One output: what it makes, whether it runs, and its sub-folder.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Output {
    pub kind: OutputKind,
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub enabled: bool,
    #[serde(default)]
    pub folder: String,
}

/// The kinds of output, with their choices.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum OutputKind {
    /// Gerber layers (copper, mask, paste, silk, outline, mechanical).
    Gerber {
        #[serde(default = "yes")]
        x2: bool,
    },
    /// Excellon drill files.
    Drill {
        #[serde(default)]
        inch: bool,
        #[serde(default)]
        merge: bool,
    },
    /// IPC-D-356 netlist for bare-board test.
    Ipc356,
    Bom,
    PickPlace,
    Testpoints,
    Odb,
    Ipc2581,
    Step {
        #[serde(default = "yes")]
        models: bool,
        #[serde(default)]
        vias: bool,
    },
    AssemblyPdf {
        #[serde(default)]
        a4: bool,
    },
    FabDrawingPdf {
        #[serde(default)]
        a4: bool,
    },
    Dxf,
}

impl OutputKind {
    /// Every kind with its usual choices, in the order a job lists them.
    pub fn all() -> Vec<OutputKind> {
        vec![
            OutputKind::Gerber { x2: true },
            OutputKind::Drill {
                inch: false,
                merge: false,
            },
            OutputKind::Ipc356,
            OutputKind::FabDrawingPdf { a4: false },
            OutputKind::Odb,
            OutputKind::Ipc2581,
            OutputKind::Bom,
            OutputKind::PickPlace,
            OutputKind::Testpoints,
            OutputKind::AssemblyPdf { a4: false },
            OutputKind::Step {
                models: true,
                vias: false,
            },
            OutputKind::Dxf,
        ]
    }

    pub fn label(&self) -> &'static str {
        match self {
            OutputKind::Gerber { .. } => "Gerber",
            OutputKind::Drill { .. } => "NC drill",
            OutputKind::Ipc356 => "IPC-D-356 netlist",
            OutputKind::Bom => "Bill of materials",
            OutputKind::PickPlace => "Pick and place",
            OutputKind::Testpoints => "Test points",
            OutputKind::Odb => "ODB++",
            OutputKind::Ipc2581 => "IPC-2581",
            OutputKind::Step { .. } => "STEP 3D model",
            OutputKind::AssemblyPdf { .. } => "Assembly drawing",
            OutputKind::FabDrawingPdf { .. } => "Fabrication drawing",
            OutputKind::Dxf => "DXF",
        }
    }

    /// The folder the default job puts it in.
    pub fn usual_folder(&self) -> &'static str {
        match self {
            OutputKind::Gerber { .. }
            | OutputKind::Drill { .. }
            | OutputKind::Ipc356
            | OutputKind::FabDrawingPdf { .. } => "Fabrication",
            OutputKind::Odb | OutputKind::Ipc2581 => "CAM",
            OutputKind::Bom
            | OutputKind::PickPlace
            | OutputKind::Testpoints
            | OutputKind::AssemblyPdf { .. } => "Assembly",
            OutputKind::Step { .. } | OutputKind::Dxf => "Mechanical",
        }
    }
}

impl Default for OutputJob {
    /// Every output, fabrication, CAM, assembly and mechanical, under
    /// `Outputs`.
    fn default() -> Self {
        OutputJob {
            name: "Outputs".into(),
            folder: "Outputs".into(),
            variant: None,
            zip: false,
            outputs: OutputKind::all()
                .into_iter()
                .map(|kind| Output {
                    folder: kind.usual_folder().into(),
                    kind,
                    enabled: true,
                })
                .collect(),
        }
    }
}

impl OutputJob {
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    pub fn from_json(text: &str) -> Result<OutputJob, String> {
        serde_json::from_str(text).map_err(|e| format!("not an output job: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_saves_and_reads_back() {
        let mut j = OutputJob::default();
        j.outputs[1].enabled = false;
        j.variant = Some("Lite".into());
        let text = j.to_json();
        assert!(text.contains("\"type\": \"Gerber\""));
        assert_eq!(OutputJob::from_json(&text).unwrap(), j);
        // Choices left out take their defaults.
        let k = OutputJob::from_json(
            r#"{"name":"x","outputs":[{"kind":{"type":"Step"}},{"kind":{"type":"Bom"},"enabled":false}]}"#,
        )
        .unwrap();
        assert_eq!(
            k.outputs[0].kind,
            OutputKind::Step {
                models: true,
                vias: false
            }
        );
        assert!(k.outputs[0].enabled && !k.outputs[1].enabled);
        assert!(OutputJob::from_json("{}").is_err());
    }
}
