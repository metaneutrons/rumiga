//! Repository commands. Keep privileged policy checks independent of emulator code.
use std::process::{Command, ExitCode};

mod cla;
mod findings;
mod policy;

fn dispatch(args: &[String]) -> Result<ExitCode, String> {
    let Some((command, rest)) = args.split_first() else {
        return Err(HELP.into());
    };
    match command.as_str() {
        "findings" => findings::run(rest)?,
        "policy" => policy::run(rest)?,
        "cla" => cla::run(rest)?,
        "reference" | "compare" => {
            let minimig = command == "compare" && rest.first().is_some_and(|s| s == "minimig");
            if command == "compare"
                && !rest
                    .first()
                    .is_some_and(|s| SUITES.lines().any(|name| name == s))
            {
                return Err(format!(
                    "Expected one of {}",
                    SUITES.split_whitespace().collect::<Vec<_>>().join(", ")
                ));
            }
            let (example, forward) = if minimig {
                ("minimig", &rest[1..])
            } else {
                ("uae", args)
            };
            let status = Command::new(env!("CARGO"))
                .args([
                    "run",
                    "--locked",
                    "--quiet",
                    "--release",
                    "-p",
                    "rumiga-conformance",
                    "--example",
                    example,
                    "--",
                ])
                .args(forward)
                .status()
                .map_err(|e| e.to_string())?;
            return Ok(ExitCode::from(
                status
                    .code()
                    .and_then(|code| u8::try_from(code).ok())
                    .unwrap_or(2),
            ));
        }
        "--help" | "-h" => println!(
            "{HELP}\n\nSuites\n{}",
            SUITES.lines().collect::<Vec<_>>().join(", ")
        ),
        _ => return Err(format!("Unknown command {command}\n{HELP}")),
    }
    Ok(ExitCode::SUCCESS)
}

const SUITES: &str = include_str!("../../conformance/suites.txt");
const HELP: &str = "cargo xtask reference build winuae|fsuae [options]
cargo xtask reference discover
cargo xtask reference record CASE --engine winuae|fsuae [--prefix N | --qualification] [--keep]
cargo xtask compare SUITE [--all | --archive PATH] [options]
cargo xtask findings check|render|show ID [options]
cargo xtask policy
cargo xtask cla OWNER/REPO NUMBER";

fn main() -> ExitCode {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    match std::env::set_current_dir(root)
        .map_err(|e| e.to_string())
        .and_then(|()| dispatch(&std::env::args().skip(1).collect::<Vec<_>>()))
    {
        Ok(status) => status,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_commands_fail_before_launch() {
        for args in [
            "",
            "typo",
            "compare",
            "compare unknown",
            "cla bad",
            "policy unknown",
            "findings missing",
        ] {
            assert!(
                dispatch(
                    &args
                        .split_whitespace()
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                )
                .is_err()
            );
        }
        assert_eq!(dispatch(&["--help".into()]).unwrap(), ExitCode::SUCCESS);
    }
}
