//! Out-of-process `DriverRpc v1` stdio and offline CLI entrypoint for `open-audioctl-driver-sony`.

use std::process::ExitCode;

use open_audioctl_contract::DriverModelSummary;
use open_audioctl_driver_runtime::ActiveJobTracker;
use open_audioctl_driver_runtime::cli::{
    CliAction, CliProfile, ServeMode, parse_cli_args, print_models_json, run_stdio,
};
use open_audioctl_driver_sony::SonyDriver;
use open_audioctl_sony::{MODELS, ModeCommand, dry_run_mode};

const BINARY: &str = "open-audioctl-driver-sony";

const USAGE: &str = "\
usage: open-audioctl-driver-sony [--proxy <URL>] [--fixture-dir <DIR>]
       open-audioctl-driver-sony models --json
       open-audioctl-driver-sony mode-dry-run [MODEL] <anc|ambient <1..=20>|off> --json

options:
  --proxy <URL>        HTTP/HTTPS/SOCKS5 proxy URL for cloud firmware requests
                       (http://, https://, socks5://, socks5h://)
  --fixture-dir <DIR>  Run deterministic offline fixture mode from DIR
  -h, --help           Show this help message";

const MODE_DRY_RUN_USAGE: &str =
    "usage: open-audioctl-driver-sony mode-dry-run [MODEL] <anc|ambient <1..=20>|off> --json";

fn parse_mode_command(tokens: &[&str]) -> Result<ModeCommand, String> {
    match tokens {
        ["anc"] => Ok(ModeCommand::Anc),
        ["off"] => Ok(ModeCommand::Off),
        ["ambient", level_str] => {
            let level = level_str
                .parse::<u8>()
                .map_err(|_| format!("invalid ambient level: {level_str}"))?;
            Ok(ModeCommand::Ambient { level })
        }
        _ => Err(MODE_DRY_RUN_USAGE.to_owned()),
    }
}

fn parse_mode_dry_run(rest: &[String]) -> Result<(Option<String>, ModeCommand), String> {
    let mut positional = Vec::with_capacity(rest.len());
    let mut seen_json = false;
    for arg in rest {
        if arg == "--json" {
            if seen_json {
                return Err("duplicate --json flag".to_owned());
            }
            seen_json = true;
        } else if arg.starts_with('-') {
            return Err(format!("unknown flag: {arg}"));
        } else {
            positional.push(arg.as_str());
        }
    }

    // Optional leading driver-id token (`sony`) passed by `open-audioctl mode-dry-run sony ...`.
    let tokens = match positional.as_slice() {
        [first, tail @ ..] if first.eq_ignore_ascii_case("sony") && !tail.is_empty() => tail,
        slice => slice,
    };

    match tokens {
        ["anc" | "off" | "ambient", ..] => Ok((None, parse_mode_command(tokens)?)),
        [model, mode_tokens @ ..] if !mode_tokens.is_empty() => {
            Ok((Some((*model).to_owned()), parse_mode_command(mode_tokens)?))
        }
        _ => Err(MODE_DRY_RUN_USAGE.to_owned()),
    }
}

fn model_summaries() -> Vec<DriverModelSummary> {
    MODELS
        .iter()
        .map(|spec| DriverModelSummary {
            driver_id: "sony".to_owned(),
            vendor: spec.vendor.to_owned(),
            slug: spec.slug.to_owned(),
            display_name: spec.display_name.to_owned(),
            kind: spec.kind,
            transports: spec.transports.iter().map(|s| (*s).to_owned()).collect(),
            supports_mode_dry_run: !spec.dry_run_modes.is_empty(),
            modes: spec.dry_run_modes.iter().map(|s| (*s).to_owned()).collect(),
            note: None,
        })
        .collect()
}

fn run_mode_dry_run(model: Option<&str>, command: ModeCommand) -> ExitCode {
    match dry_run_mode(model, command) {
        Ok(result) => match serde_json::to_string_pretty(&result) {
            Ok(json) => {
                println!("{json}");
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("open-audioctl-driver-sony: failed to serialize dry-run output: {err}");
                ExitCode::FAILURE
            }
        },
        Err(err) => {
            eprintln!("open-audioctl-driver-sony: {err}");
            ExitCode::from(2)
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let action = match parse_cli_args(&args, CliProfile::Network, USAGE) {
        Ok(action) => action,
        Err(usage) => {
            eprintln!("{usage}");
            return ExitCode::from(2);
        }
    };

    match action {
        CliAction::Help => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        CliAction::ModelsJson => print_models_json(BINARY, &model_summaries()),
        CliAction::ModeDryRun(rest) => match parse_mode_dry_run(rest) {
            Ok((model, command)) => run_mode_dry_run(model.as_deref(), command),
            Err(err) => {
                eprintln!("{err}");
                ExitCode::from(2)
            }
        },
        CliAction::Serve { mode, proxy } => {
            let tracker = ActiveJobTracker::new();
            let driver = match mode {
                ServeMode::Live => SonyDriver::live_with_proxy(tracker.clone(), proxy.as_deref()),
                ServeMode::Fixture(dir) => SonyDriver::fixture(dir.as_deref(), tracker.clone()),
            };
            run_stdio(BINARY, driver, Some(tracker))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn parses_mode_dry_run_forms_unambiguously() {
        assert_eq!(
            parse_mode_dry_run(&s(&["anc", "--json"])),
            Ok((None, ModeCommand::Anc))
        );
        assert_eq!(
            parse_mode_dry_run(&s(&["sony", "anc", "--json"])),
            Ok((None, ModeCommand::Anc))
        );
        assert_eq!(
            parse_mode_dry_run(&s(&["sony", "wh-1000xm6", "ambient", "20", "--json"])),
            Ok((
                Some("wh-1000xm6".to_owned()),
                ModeCommand::Ambient { level: 20 }
            ))
        );
        assert_eq!(
            parse_mode_dry_run(&s(&["wh-1000xm5", "off", "--json"])),
            Ok((Some("wh-1000xm5".to_owned()), ModeCommand::Off))
        );
        assert!(parse_mode_dry_run(&s(&["sony"])).is_err());
        assert!(parse_mode_dry_run(&s(&["--unknown", "anc"])).is_err());
        assert!(parse_mode_dry_run(&s(&["anc", "--json", "--json"])).is_err());
    }
}
