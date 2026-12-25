use std::error::Error;
use std::fmt::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use game_anatomy::{Platform, generate_hash, generate_hash_with_platform};

fn supported_selectors(separator: &str) -> String {
    let mut selectors = String::with_capacity(
        Platform::ALL
            .iter()
            .map(|platform| platform.slug().len())
            .sum::<usize>()
            + separator
                .len()
                .saturating_mul(Platform::ALL.len().saturating_sub(1)),
    );

    for (index, platform) in Platform::ALL.iter().enumerate() {
        if index != 0 {
            selectors.push_str(separator);
        }
        selectors.push_str(platform.slug());
    }

    selectors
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

fn usage() -> String {
    let selectors = supported_selectors("|");

    format!(
        "Usage: game-anatomy [--platform {selectors}] [--] <path>\n\n\
         Auto-selects supported media from contents or filename hints: Game Boy family \
         .gba/.gbc/.gb, Nintendo DS .nds, NES .nes/.fds, SNES .bs/.fig/.sfc/.smc/.swc,\n\
         Mega Drive / Genesis .md/.gen/.smd, Master System .sms, Game Gear .gg, Atari 2600 .a26,\n\
         Nintendo 64 .z64/.v64/.n64/.ndd, Arcade .zip/.7z/.neo, raw GameCube and Wii disc images,\n\
         WiiWare .wad files, and Sega Saturn CUE/BIN and ISO images.\n\
         For ambiguous .bin dumps, use --platform atari2600, --platform sms, or --platform gg.\n\
         Both automatic selection and --platform follow the first entry of an .m3u playlist.\n\
         Unselected .img files hash their unmodified prefix, up to 64 MiB, without console \
         detection.\n\
         Arcade hashes ROM set names without unpacking archives; .neo files hash the ROM payload.\n\
         Prints only the RetroAchievements-compatible MD5."
    )
}

fn run() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let mut path = None;
    let mut platform = None;
    let mut options = true;

    while let Some(arg) = args.next() {
        if options && arg == "--" {
            options = false;
        } else if options && (arg == "--help" || arg == "-h") {
            println!("{}", usage());

            return Ok(());
        } else if options && arg == "--platform" {
            if platform.is_some() {
                return Err("--platform may only be supplied once".into());
            }

            let value = args
                .next()
                .ok_or_else(|| format!("--platform requires {}", supported_selectors(", ")))?;

            platform = Some(
                value
                    .to_str()
                    .ok_or("platform must be valid UTF-8")?
                    .parse::<Platform>()
                    .map_err(|error| error.to_string())?,
            );
        } else if options && arg.to_str().is_some_and(|arg| arg.starts_with('-')) {
            return Err(format!(
                "unknown option {:?}; use -- before a path starting with '-'",
                arg
            ));
        } else if path.replace(PathBuf::from(arg)).is_some() {
            return Err("expected exactly one input path".into());
        }
    }

    let path = path.ok_or_else(usage)?;

    let md5 = match platform {
        Some(platform) => generate_hash_with_platform(&path, platform),
        None => generate_hash(&path),
    }
    .map_err(|error| error_report(&error))?;

    println!("{md5}");

    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("game-anatomy: {error}");

            ExitCode::FAILURE
        }
    }
}
