// Usage: mapcheck [-v] [--strict] <map zip/folder or folder of maps>...
// Prints failed maps, lost content and keys that aren't read. With --strict, exits with 1 if any
// map failed or lost content.

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let verbose = args.iter().any(|a| a == "-v");
    let strict = args.iter().any(|a| a == "--strict");
    let paths: Vec<PathBuf> = args.iter().filter(|a| !a.starts_with('-')).map(PathBuf::from).collect();

    let report = mapcheck::check::check_paths(&paths);

    if verbose {
        print!("{}", report.details);
    }
    print!("{}", report.summary());

    if strict && (!report.failed.is_empty() || !report.lost.is_empty()) {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
