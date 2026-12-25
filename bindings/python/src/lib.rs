use std::error::Error;
use std::fmt::Write;
use std::path::PathBuf;

use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyTuple};

fn parse_platform(platform: Option<&str>) -> PyResult<Option<::game_anatomy::Platform>> {
    platform
        .map(str::parse::<::game_anatomy::Platform>)
        .transpose()
        .map_err(|error| PyValueError::new_err(error.to_string()))
}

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

/// Compute a RetroAchievements-compatible identity MD5.
///
/// Accepts str or os.PathLike paths. `platform=None` auto-detects the platform;
/// supported selectors are listed in `SUPPORTED_PLATFORMS`. Invalid selectors
/// raise ValueError and hashing failures raise RuntimeError. The GIL is released
/// while reading and hashing the input.
#[pyfunction]
#[pyo3(signature = (path, *, platform=None))]
fn generate_hash(py: Python<'_>, path: PathBuf, platform: Option<&str>) -> PyResult<String> {
    let platform = parse_platform(platform)?;

    py.detach(move || match platform {
        Some(platform) => ::game_anatomy::generate_hash_with_platform(&path, platform),
        None => ::game_anatomy::generate_hash(&path),
    })
    .map_err(|error| PyRuntimeError::new_err(error_report(&error)))
}

/// Return platform metadata and a RetroAchievements-compatible identity MD5.
///
/// The returned dictionary always contains `platform`, `serial`, `identity_md5`,
/// and `retroachievements_platform_id`. It contains `file_crc32` only when the
/// selected platform provides it, and `file_md5` (lowercase MD5 of every file
/// byte) only for a directly named, regular SNES ROM or headered NES ROM of at
/// most 16 MiB.
/// `serial` is the embedded game identifier or `None` when unavailable.
/// Missing checksum keys are omitted. Path and platform selection semantics
/// match `generate_hash`.
#[pyfunction]
#[pyo3(signature = (path, *, platform=None))]
fn game_info(py: Python<'_>, path: PathBuf, platform: Option<&str>) -> PyResult<Py<PyDict>> {
    let platform = parse_platform(platform)?;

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

    if let Some(file_md5) = info.file_md5 {
        result.set_item("file_md5", file_md5)?;
    }

    result.set_item(
        "retroachievements_platform_id",
        retroachievements_platform_id,
    )?;

    Ok(result.unbind())
}

#[pymodule]
fn game_anatomy(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(generate_hash, module)?)?;
    module.add_function(wrap_pyfunction!(game_info, module)?)?;

    module.add(
        "SUPPORTED_PLATFORMS",
        PyTuple::new(
            module.py(),
            ::game_anatomy::Platform::ALL
                .iter()
                .map(|platform| platform.slug()),
        )?,
    )?;

    Ok(())
}
