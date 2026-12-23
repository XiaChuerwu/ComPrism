use std::env;
use std::process::ExitCode;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn format_usage() -> String {
    format!(
        "cprism {VERSION}\n\
         ComPrism lightweight serial bridge CLI\n\n\
         USAGE:\n\
           cprism <command> [options]\n\n\
         COMMANDS:\n\
           list                  List configured boards and runtime status\n\
           exec <target> <cmd>   Execute a command on a shared serial board\n\
           read <target>         Read recent serial output logs\n\
           key <target> <key>    Send a control key (ctrl-c, enter, esc, raw)\n\
           --mcp-stdio           Run stdio-to-HTTP MCP bridge\n\
           -V, --version         Print version information\n\
           -h, --help            Print this help message"
    )
}

fn run_args<I, S>(args: I) -> (ExitCode, String)
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut iter = args.into_iter();
    let _program = iter.next();

    match iter.next().as_ref().map(AsRef::as_ref) {
        None | Some("-h" | "--help" | "help") => (ExitCode::SUCCESS, format_usage()),
        Some("-V" | "--version") => (ExitCode::SUCCESS, format!("cprism {VERSION}")),
        Some(cmd) => (
            ExitCode::from(2),
            format!(
                "cprism {VERSION}: command '{cmd}' is not implemented in Phase 0\n\n{}",
                format_usage()
            ),
        ),
    }
}

fn main() -> ExitCode {
    let (code, output) = run_args(env::args());
    if code == ExitCode::SUCCESS {
        println!("{output}");
    } else {
        eprintln!("{output}");
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prints_version_and_usage_on_help_or_empty_args() {
        let (code, out) = run_args(["cprism"]);
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(out.contains(&format!("cprism {VERSION}")));
        assert!(out.contains("USAGE:"));

        let (code, out) = run_args(["cprism", "--version"]);
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(out, format!("cprism {VERSION}"));
    }

    #[test]
    fn unknown_command_returns_nonzero_exit_code() {
        let (code, out) = run_args(["cprism", "list"]);
        assert_ne!(code, ExitCode::SUCCESS);
        assert!(out.contains("cprism"));
    }
}
