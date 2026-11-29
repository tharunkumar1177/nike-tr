//! Fabrication output for Tron boards: Gerber X2 layers, Excellon drill files, a bill of
//! materials, and pick and place files, plus the zip bundle a board house takes.
//!
//! Writers read the board through `tron-core` and never change it. Lengths stay integer
//! nanometers until they are printed.

pub mod drill;
pub mod gerber;
pub mod layers;
pub mod number;
pub mod parts;
pub mod readiness;
pub mod time;

use std::fmt;
use std::io::{Cursor, Write};

use tron_core::copper::board_pads;
use tron_core::{Board, Side};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

pub use readiness::{Readiness, readiness};
pub use time::Timestamp;

/// One written file of the package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FabFile {
    pub name: String,
    pub contents: String,
}

/// What to export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FabOptions {
    /// Board layer names to plot, such as `F.Cu` or `Edge.Cuts`.
    pub layers: Vec<String>,
    pub drill: bool,
    pub bom: bool,
    pub placement: bool,
    /// The Tron version written into the files.
    pub version: String,
    pub created: Timestamp,
}

/// Why an export failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FabError {
    /// A requested layer isn't on the board or can't be plotted.
    UnknownLayer(String),
    /// No layer or file was selected.
    NothingSelected,
    /// The zip bundle could not be written.
    Archive(String),
}

impl fmt::Display for FabError {
    /// A sentence for the user.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FabError::UnknownLayer(name) => write!(f, "The board has no {name} layer to plot."),
            FabError::NothingSelected => f.write_str("Choose at least one layer or file."),
            FabError::Archive(message) => {
                write!(f, "The zip file could not be written: {message}")
            }
        }
    }
}

impl std::error::Error for FabError {}

/// The files of the package for `board`, named after `name`: the selected Gerber layers in
/// stack order, the drill files for the hole kinds the board has, the bill of materials,
/// and one pick and place file per side.
pub fn export(board: &Board, name: &str, options: &FabOptions) -> Result<Vec<FabFile>, FabError> {
    let nothing = !options.drill && !options.bom && !options.placement;
    if options.layers.is_empty() && nothing {
        return Err(FabError::NothingSelected);
    }
    let plottable = layers::plottable_layers(board);
    for layer in &options.layers {
        if !plottable.contains(layer) {
            return Err(FabError::UnknownLayer(layer.clone()));
        }
    }
    let provenance = gerber::Provenance {
        version: options.version.clone(),
        created: options.created.iso(),
    };
    let pads = board_pads(board);
    let mut files = Vec::new();
    for layer in &plottable {
        if !options.layers.contains(layer) {
            continue;
        }
        let Some((file_name, plot)) = layers::gerber_layer(board, name, &pads, layer) else {
            return Err(FabError::UnknownLayer(layer.clone()));
        };
        files.push(FabFile {
            name: file_name,
            contents: gerber::write(&plot, &provenance),
        });
    }
    if options.drill {
        let copper = board.copper_layer_count();
        let (plated, non_plated) = drill::holes(board, &pads);
        for (holes, is_plated, suffix) in [(plated, true, "PTH"), (non_plated, false, "NPTH")] {
            if !holes.is_empty() {
                files.push(FabFile {
                    name: format!("{name}-{suffix}.drl"),
                    contents: drill::write(&holes, is_plated, copper, &provenance),
                });
            }
        }
    }
    if options.bom {
        files.push(FabFile {
            name: format!("{name}-bom.csv"),
            contents: parts::bom(board),
        });
    }
    if options.placement {
        for (side, side_name) in [(Side::Front, "top"), (Side::Back, "bottom")] {
            files.push(FabFile {
                name: format!("{name}-{side_name}-pos.csv"),
                contents: parts::placement(board, side),
            });
        }
    }
    Ok(files)
}

/// The name of the zip bundle for a board named `name`.
pub fn bundle_name(name: &str) -> String {
    format!("{name}-fab.zip")
}

/// The files zipped with deflate, each dated `created`, so the same package always zips to
/// the same bytes. Zip dates start in 1980; an earlier clock dates the files 1980-01-01.
pub fn bundle(files: &[FabFile], created: Timestamp) -> Result<Vec<u8>, FabError> {
    let archive = |error: &dyn fmt::Display| FabError::Archive(error.to_string());
    let modified = DateTime::from_date_and_time(
        created.year,
        created.month,
        created.day,
        created.hour,
        created.minute,
        created.second,
    )
    .unwrap_or_default();
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(modified);
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for file in files {
        writer
            .start_file(file.name.as_str(), options)
            .map_err(|error| archive(&error))?;
        writer
            .write_all(file.contents.as_bytes())
            .map_err(|error| archive(&error))?;
    }
    let cursor = writer.finish().map_err(|error| archive(&error))?;
    Ok(cursor.into_inner())
}
