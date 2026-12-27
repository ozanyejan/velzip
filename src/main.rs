use std::env;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::Mutex;
use std::time::Instant;

use velzip::archive::ArchiveCreateOptions;
use velzip::formats::{
    archive_info_to_json, capabilities_to_json, convert_archive, create_universal_archive,
    detect_capabilities, extract_or_test_universal, extract_or_test_universal_filtered,
    inspect_universal_archive,
};
use velzip::{
    compress_file_with_options, decompress_file_with_threads, default_threads, ProgressCallback,
    DEFAULT_BLOCK_SIZE,
};

fn print_usage() {
    eprintln!(
        "VelZip (velzip) {} — Universal Lossless Archiver\n\
         \n\
         Usage:\n\
           velzip a <archive> <paths...> [-x <pattern>] [--no-solid] [--no-smart-store] [--no-preprocess]\n\
                                       [--auto] [--threads auto|N] [-q] [--progress-json] [--]\n\
           velzip x <archive> [-o <dir>] [--here] [--only <entry>] [-y] [--threads auto|N] [-q] [--progress-json] [--]\n\
           velzip e <archive> [-o <dir>] [--here] [--only <entry>] [-y] [--threads auto|N] [-q] [--progress-json] [--]\n\
           velzip l <archive> [--json] [--]\n\
           velzip t <archive> [--threads auto|N] [-q] [--progress-json] [--]\n\
           velzip i <archive> [--json] [--]\n\
           velzip convert <src> <dst> [--threads auto|N] [-q] [--progress-json] [--]\n\
           velzip capabilities [--json]\n\
           velzip compress <input> <output> [--no-preprocess] [--threads auto|N]\n\
           velzip decompress <input> <output> [--threads auto|N]\n",
        env!("CARGO_PKG_VERSION")
    );
}

fn fmt_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{} B", bytes)
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

fn parse_threads(val: &str) -> Result<usize, String> {
    if val.eq_ignore_ascii_case("auto") {
        Ok(default_threads())
    } else {
        let n = val
            .parse::<usize>()
            .map_err(|_| format!("Invalid --threads value '{}'", val))?;
        if n == 0 {
            return Err("--threads must be >= 1 or 'auto'".to_string());
        }
        Ok(n)
    }
}

fn make_progress_cb(quiet: bool, progress_json: bool) -> Option<Box<ProgressCallback>> {
    if quiet && !progress_json {
        return None;
    }
    let start = Instant::now();
    let lock = Mutex::new(0usize);
    Some(Box::new(move |done: usize, total: usize| {
        let mut last = lock.lock().unwrap();
        let pct = (done.saturating_mul(100))
            .checked_div(total)
            .map_or(100, |v| v.min(100));
        if progress_json {
            let elapsed = start.elapsed().as_secs_f64();
            let mut err = io::stderr();
            let _ = writeln!(
                err,
                "PROGRESS {{\"done\":{},\"total\":{},\"pct\":{},\"elapsed\":{:.2}}}",
                done, total, pct, elapsed
            );
            let _ = err.flush();
            return;
        }
        if done == total || pct >= *last + 2 || done == 1 {
            *last = pct;
            let bar_w = 24usize;
            let filled = (pct * bar_w) / 100;
            let bar: String = (0..bar_w)
                .map(|i| if i < filled { '#' } else { '-' })
                .collect();
            let elapsed = start.elapsed().as_secs_f64();
            let mut err = io::stderr();
            let _ = write!(
                err,
                "\r  [{}] {:>3}% ({}/{} blocks, {:.1}s)   ",
                bar, pct, done, total, elapsed
            );
            if done >= total {
                let _ = writeln!(err);
            }
            let _ = err.flush();
        }
    }))
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        print_usage();
        return Ok(());
    }
    if matches!(args[0].as_str(), "-v" | "--version" | "version") {
        println!("velzip {} (VelZip)", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    match args[0].as_str() {
        "capabilities" | "caps" => {
            let caps = detect_capabilities();
            if args.iter().any(|a| a == "--json") {
                println!("{}", capabilities_to_json(&caps));
            } else {
                println!("Create: {}", caps.create_extensions.join(", "));
                println!("Open  : {}", caps.open_extensions.join(", "));
            }
            Ok(())
        }
        "a" | "add" => {
            let mut positional: Vec<String> = Vec::new();
            let mut seed: u32 = 42;
            let mut threads = default_threads();
            let mut block_size = DEFAULT_BLOCK_SIZE;
            let mut enable_preprocess = true;
            let mut solid = true;
            let mut smart_store = true;
            let mut excludes: Vec<String> = Vec::new();
            let mut auto_out = false;
            let mut end_opts = false;
            let mut quiet = false;
            let mut progress_json = false;

            let mut i = 1usize;
            while i < args.len() {
                if end_opts {
                    positional.push(args[i].clone());
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    "--" => end_opts = true,
                    "--auto" => auto_out = true,
                    "--seed" => {
                        i += 1;
                        seed = args
                            .get(i)
                            .ok_or("Missing --seed")?
                            .parse()
                            .map_err(|_| "Invalid --seed")?;
                    }
                    "--threads" | "-t" => {
                        i += 1;
                        threads = parse_threads(args.get(i).ok_or("Missing --threads")?)?;
                    }
                    "--block-size" => {
                        i += 1;
                        block_size = args
                            .get(i)
                            .ok_or("Missing --block-size")?
                            .parse()
                            .map_err(|_| "Invalid --block-size")?;
                    }
                    "-x" | "--exclude" => {
                        i += 1;
                        excludes.push(args.get(i).ok_or("Missing -x pattern")?.clone());
                    }
                    "--no-solid" => solid = false,
                    "--no-smart-store" => smart_store = false,
                    "--no-preprocess" => enable_preprocess = false,
                    "-q" | "--quiet" => quiet = true,
                    "--progress-json" => progress_json = true,
                    other if other.starts_with('-') => {
                        return Err(format!("Unknown flag '{}'", other));
                    }
                    other => positional.push(other.to_string()),
                }
                i += 1;
            }
            let (archive_path, inputs): (PathBuf, Vec<PathBuf>) = if auto_out {
                if positional.is_empty() {
                    return Err("Usage: velzip a --auto <paths...>".to_string());
                }
                let first = positional[0].trim_end_matches(['\\', '/']);
                let out_path = PathBuf::from(format!("{}.vzip", first));
                let ins: Vec<PathBuf> = positional.iter().map(PathBuf::from).collect();
                (out_path, ins)
            } else {
                if positional.len() < 2 {
                    return Err("Usage: velzip a <archive> <paths...> [options]".to_string());
                }
                (
                    PathBuf::from(&positional[0]),
                    positional[1..].iter().map(PathBuf::from).collect(),
                )
            };

            let opts = ArchiveCreateOptions {
                model: "velzip".to_string(),
                seed,
                block_size,
                threads,
                enable_preprocess,
                solid,
                smart_store,
                excludes,
            };
            let cb = make_progress_cb(quiet, progress_json);
            let sum = create_universal_archive(&archive_path, &inputs, &opts, cb.as_deref())?;
            if !quiet {
                let pct = if sum.total_orig_bytes > 0 {
                    100.0 * (sum.archive_bytes as f64) / (sum.total_orig_bytes as f64)
                } else {
                    0.0
                };
                let speed = (sum.total_orig_bytes as f64 / 1024.0) / sum.elapsed_secs.max(1e-6);
                println!(
                    "Archived [{}] -> {} | {} files, {} dirs | {} -> {} ({:.2}%) | {:.2}s ({:.1} KB/s)",
                    sum.format,
                    archive_path.display(),
                    sum.num_files,
                    sum.num_dirs,
                    fmt_size(sum.total_orig_bytes),
                    fmt_size(sum.archive_bytes),
                    pct,
                    sum.elapsed_secs,
                    speed
                );
            }
            Ok(())
        }
        "x" | "e" | "extract" => {
            let flat = args[0] == "e";
            let mut archive_arg: Option<String> = None;
            let mut dest_dir = PathBuf::from(".");
            let mut extract_here = false;
            let mut only_entry: Option<String> = None;
            let mut end_opts = false;
            let mut overwrite = false;
            let mut threads = default_threads();
            let mut quiet = false;
            let mut progress_json = false;

            let mut i = 1usize;
            while i < args.len() {
                if end_opts {
                    if archive_arg.is_none() {
                        archive_arg = Some(args[i].clone());
                    } else {
                        dest_dir = PathBuf::from(&args[i]);
                    }
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    "--" => end_opts = true,
                    "--here" => extract_here = true,
                    "--only" => {
                        i += 1;
                        only_entry = Some(args.get(i).ok_or("Missing --only entry path")?.clone());
                    }
                    "-o" | "--output" => {
                        i += 1;
                        dest_dir = PathBuf::from(args.get(i).ok_or("Missing -o directory")?);
                    }
                    "-y" | "--yes" | "--overwrite" => overwrite = true,
                    "--threads" | "-t" => {
                        i += 1;
                        threads = parse_threads(args.get(i).ok_or("Missing --threads")?)?;
                    }
                    "-q" | "--quiet" => quiet = true,
                    "--progress-json" => progress_json = true,
                    other if other.starts_with("-o") && other.len() > 2 => {
                        dest_dir = PathBuf::from(&other[2..]);
                    }
                    other if other.starts_with('-') => {
                        return Err(format!("Unknown flag '{}'", other));
                    }
                    other => {
                        if archive_arg.is_none() {
                            archive_arg = Some(other.to_string());
                        } else {
                            dest_dir = PathBuf::from(other);
                        }
                    }
                }
                i += 1;
            }
            let arch = archive_arg.ok_or("Usage: velzip x <archive> [-o <dir>] [-y]")?;
            if extract_here {
                let p = Path::new(&arch);
                dest_dir = p
                    .parent()
                    .filter(|par| !par.as_os_str().is_empty())
                    .unwrap_or_else(|| Path::new("."))
                    .to_path_buf();
            }
            let cb = make_progress_cb(quiet, progress_json);
            let (info, files_n, elapsed) = extract_or_test_universal_filtered(
                Path::new(&arch),
                Some(&dest_dir),
                flat,
                overwrite,
                threads,
                only_entry.as_deref(),
                cb.as_deref(),
            )?;
            if !quiet {
                println!(
                    "Extracted [{}] {} -> {} | {} files | {} | {:.2}s",
                    info.format,
                    arch,
                    dest_dir.display(),
                    files_n,
                    fmt_size(info.total_orig_size),
                    elapsed
                );
            }
            Ok(())
        }
        "l" | "list" | "i" | "info" => {
            let info_mode = matches!(args[0].as_str(), "i" | "info");
            let mut archive_arg: Option<String> = None;
            let mut as_json = false;
            let mut end_opts = false;
            for a in &args[1..] {
                if end_opts {
                    archive_arg = Some(a.clone());
                    continue;
                }
                match a.as_str() {
                    "--" => end_opts = true,
                    "--json" => as_json = true,
                    other if other.starts_with('-') => {
                        return Err(format!("Unknown flag '{}'", other));
                    }
                    other => archive_arg = Some(other.to_string()),
                }
            }
            let arch = archive_arg.ok_or("Usage: velzip l <archive> [--json]")?;
            let info = inspect_universal_archive(Path::new(&arch))?;
            if as_json {
                println!("{}", archive_info_to_json(&info));
                return Ok(());
            }

            let ratio = if info.total_orig_size > 0 {
                100.0 * (info.archive_size as f64) / (info.total_orig_size as f64)
            } else {
                0.0
            };
            println!("Archive : {}", arch);
            println!("Format  : {} | {}", info.format, info.method_summary);
            println!(
                "Summary : {} files, {} dirs | Original: {} -> Packed: {} ({:.2}%)",
                info.num_files,
                info.num_dirs,
                fmt_size(info.total_orig_size),
                fmt_size(info.archive_size),
                ratio
            );
            if !info_mode {
                println!("{}", "-".repeat(96));
                println!(
                    "{:<4} {:>12}  {:<13}  {:<12}  Path",
                    "Type", "Size", "Method", "SHA-256"
                );
                println!("{}", "-".repeat(96));
                for e in &info.entries {
                    let ty = if e.is_dir { "DIR" } else { "FILE" };
                    let sz = if e.is_dir {
                        "-".to_string()
                    } else {
                        fmt_size(e.orig_size)
                    };
                    println!(
                        "{:<4} {:>12}  {:<13}  {:<12}  {}",
                        ty, sz, e.method, e.sha256_short, e.path
                    );
                }
                println!("{}", "-".repeat(96));
            }
            Ok(())
        }
        "t" | "test" => {
            let mut archive_arg: Option<String> = None;
            let mut threads = default_threads();
            let mut quiet = false;
            let mut progress_json = false;
            let mut end_opts = false;
            let mut i = 1usize;
            while i < args.len() {
                if end_opts {
                    archive_arg = Some(args[i].clone());
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    "--" => end_opts = true,
                    "--threads" | "-t" => {
                        i += 1;
                        threads = parse_threads(args.get(i).ok_or("Missing --threads")?)?;
                    }
                    "-q" | "--quiet" => quiet = true,
                    "--progress-json" => progress_json = true,
                    other if other.starts_with('-') => {
                        return Err(format!("Unknown flag '{}'", other));
                    }
                    other => archive_arg = Some(other.to_string()),
                }
                i += 1;
            }
            let arch = archive_arg.ok_or("Usage: velzip t <archive> [--threads auto|N]")?;
            let cb = make_progress_cb(quiet, progress_json);
            let (info, files_n, elapsed) = extract_or_test_universal(
                Path::new(&arch),
                None,
                false,
                true,
                threads,
                cb.as_deref(),
            )?;
            if !quiet {
                println!(
                    "OK [{}] {} | {} files verified | {:.2}s",
                    info.format, arch, files_n, elapsed
                );
            }
            Ok(())
        }
        "convert" | "conv" => {
            let mut positional: Vec<String> = Vec::new();
            let mut seed: u32 = 42;
            let mut threads = default_threads();
            let mut enable_preprocess = true;
            let mut solid = true;
            let mut smart_store = true;
            let mut quiet = false;
            let mut progress_json = false;
            let mut end_opts = false;

            let mut i = 1usize;
            while i < args.len() {
                if end_opts {
                    positional.push(args[i].clone());
                    i += 1;
                    continue;
                }
                match args[i].as_str() {
                    "--" => end_opts = true,
                    "--threads" | "-t" => {
                        i += 1;
                        threads = parse_threads(args.get(i).ok_or("Missing --threads")?)?;
                    }
                    "--no-solid" => solid = false,
                    "--no-smart-store" => smart_store = false,
                    "--no-preprocess" => enable_preprocess = false,
                    "--seed" => {
                        i += 1;
                        seed = args
                            .get(i)
                            .ok_or("Missing --seed")?
                            .parse()
                            .map_err(|_| "Invalid --seed")?;
                    }
                    "-q" | "--quiet" => quiet = true,
                    "--progress-json" => progress_json = true,
                    other if other.starts_with('-') => {
                        return Err(format!("Unknown flag '{}'", other));
                    }
                    other => positional.push(other.to_string()),
                }
                i += 1;
            }
            if positional.len() != 2 {
                return Err("Usage: velzip convert <src> <dst> [options]".to_string());
            }
            let opts = ArchiveCreateOptions {
                model: "velzip".to_string(),
                seed,
                block_size: DEFAULT_BLOCK_SIZE,
                threads,
                enable_preprocess,
                solid,
                smart_store,
                excludes: Vec::new(),
            };
            let cb = make_progress_cb(quiet, progress_json);
            let (src_bytes, sum) = convert_archive(
                Path::new(&positional[0]),
                Path::new(&positional[1]),
                &opts,
                cb.as_deref(),
            )?;
            if !quiet {
                println!(
                    "Converted {} ({}) -> {} ({}) | {} files | {:.2}s",
                    positional[0],
                    fmt_size(src_bytes),
                    positional[1],
                    fmt_size(sum.archive_bytes),
                    sum.num_files,
                    sum.elapsed_secs
                );
            }
            Ok(())
        }
        "compress" => {
            if args.len() < 3 {
                return Err(
                    "Usage: velzip compress <input> <output> [--no-preprocess] [--threads auto|N]"
                        .to_string(),
                );
            }
            let input = &args[1];
            let output = &args[2];
            let mut seed: u32 = 42;
            let mut threads = default_threads();
            let mut block_size = DEFAULT_BLOCK_SIZE;
            let mut enable_preprocess = true;
            let mut i = 3;
            while i < args.len() {
                match args[i].as_str() {
                    "--no-preprocess" => enable_preprocess = false,
                    "--seed" => {
                        i += 1;
                        seed = args
                            .get(i)
                            .ok_or("Missing --seed value")?
                            .parse()
                            .map_err(|_| "Invalid --seed integer")?;
                    }
                    "--threads" => {
                        i += 1;
                        threads = parse_threads(args.get(i).ok_or("Missing --threads value")?)?;
                    }
                    "--block-size" => {
                        i += 1;
                        block_size = args
                            .get(i)
                            .ok_or("Missing --block-size value")?
                            .parse()
                            .map_err(|_| "Invalid --block-size integer")?;
                    }
                    other => return Err(format!("Unknown argument '{}'", other)),
                }
                i += 1;
            }
            let stats = compress_file_with_options(
                Path::new(input),
                Path::new(output),
                "velzip",
                seed,
                block_size,
                threads,
                enable_preprocess,
            )?;
            println!(
                "Compressed {} ({} B) -> {} ({} B, {:.2}%) | {:.3}s | sha256={}...",
                input,
                stats.original_size,
                output,
                stats.compressed_size,
                stats.ratio * 100.0,
                stats.elapsed_seconds,
                &stats.sha256_hex[..16]
            );
            Ok(())
        }
        "decompress" => {
            if args.len() < 3 {
                return Err(
                    "Usage: velzip decompress <input> <output> [--threads auto|N]".to_string(),
                );
            }
            let input = &args[1];
            let output = &args[2];
            let mut threads = default_threads();
            let mut i = 3;
            while i < args.len() {
                match args[i].as_str() {
                    "--threads" => {
                        i += 1;
                        threads = parse_threads(args.get(i).ok_or("Missing --threads value")?)?;
                    }
                    other => return Err(format!("Unknown argument '{}'", other)),
                }
                i += 1;
            }
            let stats = decompress_file_with_threads(Path::new(input), Path::new(output), threads)?;
            println!(
                "Decompressed {} ({} B) -> {} ({} B) | {:.3}s | sha256={}... [OK={}]",
                input,
                stats.compressed_size,
                output,
                stats.decompressed_size,
                stats.elapsed_seconds,
                &stats.sha256_hex[..16],
                stats.sha256_verified
            );
            Ok(())
        }
        other => Err(format!(
            "Unknown command '{}'. Run `velzip --help` for usage.",
            other
        )),
    }
}

fn main() {
    if let Err(err) = run() {
        eprintln!("Error: {}", err);
        process::exit(1);
    }
}
