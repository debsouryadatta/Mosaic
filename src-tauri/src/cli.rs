//! Command line options shared by the `mosaic` and `mosaic-headless` programs.

use std::ffi::OsString;

pub const USAGE: &str = "\
Usage: mosaic [--headless] [--workspace <folder>]
       mosaic-headless [--workspace <folder>]

  --headless            Run without a window until Ctrl+C or POST /api/shutdown
  --workspace <folder>  Open this project folder
  --help                Show this help
  --version             Show the version

Without --workspace, Mosaic opens MOSAIC_WORKSPACE, the most recent workspace, or the
project folder it was started in.";

#[derive(Debug, Default, PartialEq)]
pub struct Options {
    pub headless: bool,
    pub workspace: Option<String>,
    pub help: bool,
    pub version: bool,
    /// The first argument that made no sense, as a message.
    pub problem: Option<String>,
}

impl Options {
    pub fn from_env() -> Self {
        Self::parse(std::env::args_os().skip(1))
    }

    fn parse(args: impl IntoIterator<Item = OsString>) -> Self {
        let mut options = Self::default();
        let mut args = args.into_iter().map(|arg| arg.to_string_lossy().into_owned());
        while let Some(arg) = args.next() {
            let mut problem = None;
            match arg.split_once('=').map_or((arg.as_str(), None), |(name, value)| (name, Some(value))) {
                ("--headless", None) => options.headless = true,
                ("--help" | "-h", None) => options.help = true,
                ("--version" | "-V", None) => options.version = true,
                ("--workspace", value) => match value.map(str::to_string).or_else(|| args.next()) {
                    Some(path) if !path.trim().is_empty() && !path.starts_with("--") => {
                        options.workspace = Some(absolute(&path));
                    }
                    _ => problem = Some("--workspace needs a folder.".to_string()),
                },
                _ => problem = Some(format!("Unknown option: {arg}")),
            }
            options.problem = options.problem.or(problem);
        }
        options
    }
}

/// Relative folders start from where the command was run.
fn absolute(path: &str) -> String {
    let relative = !path.starts_with('~') && std::path::Path::new(path).is_relative();
    let joined = std::env::current_dir().ok().filter(|_| relative).map(|dir| dir.join(path));
    let Some(joined) = joined else { return path.to_string() };
    crate::platform::canonicalize(&joined).unwrap_or(joined).to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Options {
        Options::parse(args.iter().map(OsString::from))
    }

    #[test]
    fn parses_options() {
        assert_eq!(parse(&[]), Options::default());
        let options = parse(&["--workspace", "~/Trip", "--headless"]);
        assert_eq!((options.headless, options.workspace.as_deref()), (true, Some("~/Trip")));
        assert_eq!(parse(&["--workspace=~/a=b"]).workspace.as_deref(), Some("~/a=b"));
        let here = crate::platform::canonicalize(&std::env::current_dir().unwrap()).unwrap();
        assert_eq!(parse(&["--workspace", "."]).workspace.as_deref(), here.to_str());
    }

    #[test]
    fn reports_the_first_problem() {
        assert!(parse(&["--workspace"]).problem.unwrap().contains("needs a folder"));
        let options = parse(&["--workspace", "--headless"]);
        assert!(options.problem.is_some() && options.workspace.is_none());
        assert_eq!(parse(&["-psn_0_1", "--nope"]).problem.unwrap(), "Unknown option: -psn_0_1");
    }
}
