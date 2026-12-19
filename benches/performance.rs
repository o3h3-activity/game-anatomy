use std::error::Error;
use std::path::Path;
use std::time::Instant;

use game_anatomy::{
    Platform, game_info, game_info_with_platform, generate_hash, generate_hash_with_platform,
};

/// Whole-process peak RSS from Linux `VmHWM`. Other platforms report `null`:
/// `getrusage` needs `unsafe` FFI, which the workspace forbids.
fn peak_rss_kib() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        status.lines().find_map(|line| {
            line.strip_prefix("VmHWM:")?
                .split_whitespace()
                .next()?
                .parse()
                .ok()
        })
    }

    #[cfg(not(target_os = "linux"))]
    None
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args: Vec<_> = std::env::args_os().skip(1).collect();

    if args.last().is_some_and(|arg| arg == "--bench") {
        args.pop();
    }

    if args.is_empty() {
        return Ok(());
    }

    if !(3..=4).contains(&args.len()) {
        return Err("usage: performance <hash|info> <platform|auto> <path> [iterations]".into());
    }

    let metadata = match args[0].to_str() {
        Some("hash") => false,
        Some("info") => true,
        _ => return Err("mode must be hash or info".into()),
    };

    let selector = args[1].to_str().ok_or("platform must be UTF-8")?;
    let platform = if selector == "auto" {
        None
    } else {
        Some(selector.parse::<Platform>()?)
    };

    let path = Path::new(&args[2]);
    let iterations: u32 = args.get(3).map_or(Ok(1), |arg| {
        arg.to_str()
            .ok_or("iterations must be UTF-8")?
            .parse()
            .map_err(|_| "invalid iterations")
    })?;

    if iterations == 0 {
        return Err("iterations must be positive".into());
    }

    let run = || match (metadata, platform) {
        (false, None) => generate_hash(path),
        (false, Some(platform)) => generate_hash_with_platform(path, platform),

        (true, None) => game_info(path).map(|info| info.identity_md5),
        (true, Some(platform)) => {
            game_info_with_platform(path, platform).map(|info| info.identity_md5)
        }
    };

    let expected = run()?;
    let started = Instant::now();

    for _ in 0..iterations {
        let digest = run()?;

        if digest != expected {
            return Err("hash changed between iterations".into());
        }

        std::hint::black_box(digest);
    }

    let elapsed_ns = started.elapsed().as_nanos();
    let rss = peak_rss_kib().map_or_else(|| "null".to_owned(), |rss| rss.to_string());

    println!(
        "{{\"elapsed_ns\":{elapsed_ns},\"iterations\":{iterations},\"peak_rss_kib\":{rss},\"identity_md5\":\"{expected}\"}}"
    );
    Ok(())
}
