#![forbid(unsafe_code)]
use inno_data::Package;
use std::io::{self, Write};
use std::path::Path;

const USAGE: &str = "usage: inno-data list PACKAGE [ZIP_MEMBER]\n       inno-data extract PACKAGE NEW_DIR [ZIP_MEMBER] [--max-bytes N]";

fn usage() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, USAGE)
}

fn run() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let op = args.next().ok_or_else(usage)?;
    if op == "--help" || op == "-h" {
        println!("{USAGE}");
        return Ok(());
    }
    let path = args.next().ok_or_else(usage)?;
    let mut tail = args.collect::<Vec<_>>();
    let mut budget = 4u64 << 30;
    let dest = if op == "extract" && !tail.is_empty() {
        let dir = tail.remove(0);
        if tail.len() >= 2 && tail[tail.len() - 2] == "--max-bytes" {
            budget = tail
                .pop()
                .unwrap()
                .to_str()
                .ok_or_else(usage)?
                .parse()
                .map_err(|_| usage())?;
            tail.pop();
        }
        Some(dir)
    } else if op == "list" {
        None
    } else {
        return Err(usage());
    };
    let member = match tail.as_slice() {
        [] => None,
        [name] if name != "--max-bytes" => Some(name.to_str().ok_or_else(usage)?),
        _ => return Err(usage()),
    };
    let mut package = Package::open(path, member)?;
    if let Some(dir) = dest {
        let total = package.extract(dir, budget)?;
        eprintln!("Wrote {total} bytes. Review variants before using any files.");
    } else {
        let mut stdout = io::BufWriter::new(io::stdout().lock());
        writeln!(stdout, "index\tbytes\tpath\toutput\tfields")?;
        for entry in package.entries() {
            writeln!(
                stdout,
                "{}\t{}\t{}\t{}\t{:?}",
                entry.index,
                entry.size,
                entry.path.display(),
                entry.output.as_deref().unwrap_or(Path::new("-")).display(),
                entry.fields
            )?;
        }
        stdout.flush()?;
        eprintln!(
            "Inno {} ({} entries)",
            package.version(),
            package.entries().len()
        );
    }
    Ok(())
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("inno-data: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
