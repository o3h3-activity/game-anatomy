use std::path::PathBuf;

use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyDict;

/// Return platform, serial, identity_md5, and retroachievements_platform_id.
///
/// Accepts str or os.PathLike paths. Serial is None when unavailable. Releases
/// the GIL while reading media. Hashing failures raise RuntimeError.
/// platform=None uses contents or NES .nes/.fds and SNES .bs/.fig/.sfc/.smc/.swc hints.
/// "ps1", "ps2", "psp", "snes", or "nes" explicitly selects a hasher without detection
/// or fallback, overriding filename hints. Invalid selectors raise ValueError.
/// Cartridge ROMs return serial=None; SNES uses console ID 3, NES uses ID 7.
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
        .map_err(|error| PyRuntimeError::new_err(error.to_string()))?;

    let result = PyDict::new(py);
    result.set_item("platform", info.platform)?;
    result.set_item("serial", info.serial)?;
    result.set_item("identity_md5", info.identity_md5)?;
    result.set_item(
        "retroachievements_platform_id",
        info.retroachievements_platform_id,
    )?;

    Ok(result.unbind())
}

#[pymodule]
fn game_anatomy(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(generate_hash, module)?)
}
