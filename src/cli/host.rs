use clat::client_ports::presentation::{LocaleContext, UiMessage};
use std::process::ExitCode;

pub(super) fn run_default_tui(locale: LocaleContext) -> ExitCode {
    use clat::client_ports::host::HostClient;
    use std::io::{IsTerminal, Write};
    let run = || -> Result<clat::tui::TuiExit, clat::client_ports::presentation::PresentedText> {
        if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
            return Err(locale.text("cli.terminal_required").into());
        }
        let project = clat::Project::current().map_err(|error| error.to_string())?;
        let trust = HostClient::project_needs_trust(&project)?;
        if trust {
            eprintln!(
                "{}",
                locale.render(
                    &UiMessage::new("cli.trust_project")
                        .arg("path", project.root().display().to_string())
                )
            );
            std::io::stderr()
                .flush()
                .map_err(|error| error.to_string())?;
            let mut answer = String::new();
            std::io::stdin()
                .read_line(&mut answer)
                .map_err(|error| error.to_string())?;
            if !matches!(answer.trim(), "y" | "Y" | "yes") {
                return Ok(clat::tui::TuiExit::Done);
            }
        }
        let client = if cargo_dev_launch() {
            HostClient::spawn_or_attach_cargo_dev(&project, trust, locale)?
        } else {
            HostClient::spawn_or_attach_with_locale(&project, trust, locale)?
        };
        clat::tui::run_host_client_with_locale(project, client, locale)
            .map_err(|error| error.to_string().into())
    };
    match run() {
        Ok(exit) => crate::finish_tui_exit(exit),
        Err(error) => {
            eprintln!("clat: {}", error.render(locale));
            ExitCode::FAILURE
        }
    }
}

fn cargo_dev_launch() -> bool {
    cfg!(debug_assertions)
        && option_env!("CLAT_OFFICIAL_RELEASE") != Some("1")
        && std::env::var_os("CARGO").is_some()
        && std::env::var_os("CARGO_MANIFEST_DIR").as_deref()
            == Some(std::ffi::OsStr::new(env!("CARGO_MANIFEST_DIR")))
}

pub(super) fn run_host_command(
    args: impl Iterator<Item = String>,
    locale: LocaleContext,
) -> ExitCode {
    let mut args = args.peekable();
    if args.peek().is_some_and(|arg| arg == "start") {
        args.next();
        return match clat::client_ports::host::HostClient::start_command_with_locale(args, locale) {
            Ok(message) => {
                println!("{}", locale.render(&message));
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("clat: {}", error.render(locale));
                ExitCode::FAILURE
            }
        };
    }
    let args = match clat::client_ports::host::HostManagementArgs::parse_presented(args) {
        Ok(args) => args,
        Err(error) => {
            eprintln!("clat: {}", locale.render(&error));
            return ExitCode::from(2);
        }
    };
    match args.execute_presented() {
        Ok(message) => {
            println!("{}", locale.render(&message));
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!(
                "{}",
                locale
                    .render(&UiMessage::new("common.error").arg_message("detail", error.message()))
            );
            ExitCode::FAILURE
        }
    }
}
