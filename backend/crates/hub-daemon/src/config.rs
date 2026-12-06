//! Settings from the command line, then the environment, then the defaults.

use std::ffi::OsString;
use std::path::PathBuf;

use anyhow::{Context, anyhow, bail};

const DEFAULT_PORT: u16 = 7788;
const PORT_ENV: &str = "DEVOPS_HUB_PORT";
const DATA_DIR_ENV: &str = "DEVOPS_HUB_DATA_DIR";
const UI_DIR_ENV: &str = "DEVOPS_HUB_UI_DIR";
// Where `pnpm build` puts the UI in the repository this binary was built from.
const DEFAULT_UI_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../frontend/dist");

pub const USAGE: &str = "\
Usage: hub-daemon [--port <port>] [--data-dir <folder>] [--ui-dir <folder>]

  --port      port on 127.0.0.1 (DEVOPS_HUB_PORT, default 7788)
  --data-dir  workspaces, state and logs (DEVOPS_HUB_DATA_DIR,
              default ~/Library/Application Support/devops-hub)
  --ui-dir    built web UI (DEVOPS_HUB_UI_DIR, default frontend/dist of the repository)";

#[derive(Debug, PartialEq)]
pub struct Config {
    pub port: u16,
    pub data_dir: PathBuf,
    pub ui_dir: PathBuf,
}

/// `None` when only the usage text was asked for.
pub fn parse(
    arguments: impl IntoIterator<Item = OsString>,
    environment: impl Fn(&str) -> Option<OsString>,
    default_data_dir: Option<PathBuf>,
) -> anyhow::Result<Option<Config>> {
    let (mut port, mut data_dir, mut ui_dir) = (None, None, None);
    let mut arguments = arguments.into_iter();
    while let Some(argument) = arguments.next() {
        let slot = match argument.to_str() {
            Some("--help" | "-h") => return Ok(None),
            Some("--port") => &mut port,
            Some("--data-dir") => &mut data_dir,
            Some("--ui-dir") => &mut ui_dir,
            _ => bail!("unknown argument {argument:?}\n\n{USAGE}"),
        };
        let value = arguments
            .next()
            .ok_or_else(|| anyhow!("{argument:?} needs a value"))?;
        *slot = Some(value);
    }
    let setting = |given: Option<OsString>, name: &str| {
        given.or_else(|| environment(name).filter(|value| !value.is_empty()))
    };

    let port = match setting(port, PORT_ENV) {
        Some(text) => text
            .to_str()
            .and_then(|text| text.parse().ok())
            .with_context(|| format!("not a port number: {text:?}"))?,
        None => DEFAULT_PORT,
    };
    let data_dir = setting(data_dir, DATA_DIR_ENV)
        .map(PathBuf::from)
        .or(default_data_dir)
        .context("no home folder; give --data-dir")?;
    let ui_dir =
        setting(ui_dir, UI_DIR_ENV).map_or_else(|| PathBuf::from(DEFAULT_UI_DIR), PathBuf::from);
    Ok(Some(Config {
        port,
        data_dir,
        ui_dir,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(arguments: &[&str], environment: &[(&str, &str)]) -> anyhow::Result<Option<Config>> {
        parse(
            arguments.iter().map(OsString::from),
            |name| {
                environment
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| OsString::from(value))
            },
            Some("/data".into()),
        )
    }

    #[test]
    fn a_flag_wins_over_the_environment_which_wins_over_the_default() {
        let defaults = run(&[], &[]).unwrap().unwrap();
        assert_eq!((defaults.port, defaults.data_dir), (7788, "/data".into()));
        assert!(defaults.ui_dir.ends_with("frontend/dist"));

        let environment = [
            (PORT_ENV, "8000"),
            (DATA_DIR_ENV, "/env"),
            (UI_DIR_ENV, "/ui"),
        ];
        let from_environment = run(&[], &environment).unwrap().unwrap();
        assert_eq!(
            from_environment,
            Config {
                port: 8000,
                data_dir: "/env".into(),
                ui_dir: "/ui".into()
            }
        );

        let flags = ["--port", "9000", "--data-dir", "/flag"];
        let from_flags = run(&flags, &environment).unwrap().unwrap();
        assert_eq!(
            (from_flags.port, from_flags.data_dir),
            (9000, "/flag".into())
        );
    }

    #[test]
    fn wrong_arguments_are_reported() {
        assert!(run(&["--help"], &[]).unwrap().is_none());
        for arguments in [&["--port"][..], &["--port", "x"], &["--host", "0.0.0.0"]] {
            assert!(run(arguments, &[]).is_err(), "{arguments:?}");
        }
    }
}
