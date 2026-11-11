use std::error::Error;
use std::fmt::Write;
use std::path::PathBuf;

use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyDict;

/// Render `error` followed by each `source()` cause, which messages omit.
fn error_report(error: &dyn Error) -> String {
    let mut report = error.to_string();
    let mut source = error.source();

    while let Some(cause) = source {
        let _ = write!(report, ": {cause}");

        source = cause.source();
    }

    report
}

/// Return platform, serial, identity_md5, and retroachievements_platform_id.
/// NES, SNES, and DS additionally return file_crc32.
///
/// Accepts str or os.PathLike paths. Serial is None when unavailable. Releases
/// the GIL while reading media. Hashing failures raise RuntimeError.
/// platform=None uses contents or DS .nds, NES .nes/.fds, and SNES .bs/.fig/.sfc/.smc/.swc hints.
/// Automatic .img inputs use an unmodified file-prefix hash capped at 64 MiB;
/// metadata is platform="unknown", serial=None, and console ID 0, without extraction.
/// "ps1", "ps2", "psp", "snes", "nes", or "nds" explicitly selects a hasher without detection
/// or fallback, overriding filename hints. Invalid selectors raise ValueError.
/// Cartridge ROMs return serial=None; SNES uses console ID 3, NES ID 7, and DS ID 18.
/// file_crc32 is the complete ROM file's IEEE CRC32 as 8 lowercase hex digits.
/// It includes headers, wrappers, and padding stored in the file, has no size cap,
/// and is omitted for other platforms.
/// Explicit selection bypasses the generic IMG fallback.
#[pyfunction]
#[pyo3(signature = (path, *, platform=None))]
fn generate_hash(py: Python<'_>, path: PathBuf, platform: Option<&str>) -> PyResult<Py<PyDict>> {
    let platform = platform
        .map(str::parse::<::game_anatomy::Platform>)
        .transpose()
        .map_err(|error| PyValueError::new_err(error.to_string()))?;

    let info = py
        .detach(move || match platform {
            Some(platform) => ::game_anatomy::game_info_with_platform(&path, platform),
            None => ::game_anatomy::game_info(&path),
        })
        .map_err(|error| PyRuntimeError::new_err(error_report(&error)))?;

    let platform_slug = info.platform_slug();
    let retroachievements_platform_id = info.retroachievements_platform_id();
    let result = PyDict::new(py);
    result.set_item("platform", platform_slug)?;
    result.set_item("serial", info.serial)?;
    result.set_item("identity_md5", info.identity_md5)?;

    if let Some(file_crc32) = info.file_crc32 {
        result.set_item("file_crc32", file_crc32)?;
    }

    result.set_item(
        "retroachievements_platform_id",
        retroachievements_platform_id,
    )?;

    Ok(result.unbind())
}

#[pymodule]
fn game_anatomy(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(generate_hash, module)?)
}
