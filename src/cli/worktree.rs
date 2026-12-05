use clat::Project;
use clat::client_ports::host::HostClient;
use clat::client_ports::presentation::{LocaleContext, PresentedText, UiMessage};
use serde_json::{Value, json};
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "worktree.cli_usage";

pub(super) fn run(args: impl Iterator<Item = String>, locale: LocaleContext) -> ExitCode {
    match execute(args.collect(), locale) {
        Ok(exit) => exit,
        Err(error) => {
            eprintln!("clat: {}", error.render(locale));
            ExitCode::FAILURE
        }
    }
}

struct Options {
    action: String,
    subject: Option<String>,
    values: Value,
    json: bool,
    yes: bool,
    trust: bool,
    open: bool,
    fork: Option<String>,
    operation_id: Option<String>,
}

fn parse(args: Vec<String>) -> Result<Options, PresentedText> {
    let mut args = args.into_iter();
    let action = args.next().unwrap_or_else(|| "list".to_owned());
    if !matches!(
        action.as_str(),
        "list" | "create" | "open" | "remove" | "restore"
    ) {
        return Err(UiMessage::new(USAGE).into());
    }
    let mut options = Options {
        action,
        subject: None,
        values: json!({}),
        json: false,
        yes: false,
        trust: false,
        open: false,
        fork: None,
        operation_id: None,
    };
    while let Some(arg) = args.next() {
        match (options.action.as_str(), arg.as_str()) {
            (_, "--json") => options.json = true,
            (_, "--trust") => options.trust = true,
            ("create" | "remove" | "restore", "--yes") => options.yes = true,
            ("create" | "restore", "--open") => options.open = true,
            ("create", "--carry") => options.values["carry"] = json!(true),
            ("create", "--existing-branch") => options.values["existing_branch"] = json!(true),
            ("create", "--fork") => {
                options.fork = Some(
                    args.next()
                        .filter(|id| !id.is_empty() && !id.starts_with("--"))
                        .ok_or_else(|| UiMessage::new(USAGE))?,
                );
            }
            ("create" | "remove" | "restore", "--operation-id") => {
                options.operation_id = Some(
                    args.next()
                        .filter(|id| uuid::Uuid::parse_str(id).is_ok())
                        .ok_or_else(|| UiMessage::new(USAGE))?,
                );
            }
            ("restore", "--at-removed-head") => options.values["at_removed_head"] = json!(true),
            ("restore", "--accept-branch-tip") => options.values["accept_branch_tip"] = json!(true),
            ("create", "--base" | "--branch" | "--path") | ("restore", "--branch") => {
                let value = args.next().ok_or_else(|| UiMessage::new(USAGE))?;
                let value = if arg == "--path" {
                    std::path::absolute(value)
                        .map_err(|error| error.to_string())?
                        .to_string_lossy()
                        .into_owned()
                } else {
                    value
                };
                options.values[&arg[2..]] = json!(value);
            }
            ("create" | "open" | "remove" | "restore", _)
                if !arg.starts_with('-') && options.subject.is_none() =>
            {
                options.subject = Some(arg)
            }
            _ => return Err(UiMessage::new(USAGE).into()),
        }
    }
    if options.action != "list" && options.subject.is_none() {
        return Err(UiMessage::new(USAGE).into());
    }
    Ok(options)
}

fn execute(args: Vec<String>, locale: LocaleContext) -> Result<ExitCode, PresentedText> {
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "--help" | "-h"))
    {
        println!("{}", locale.text(USAGE));
        return Ok(ExitCode::SUCCESS);
    }
    let mut options = parse(args)?;
    if options.open || options.action == "open" {
        require_terminal()?;
    }
    let project = Project::current().map_err(|error| error.to_string())?;
    let trust = trust_project(&project, options.trust, locale)?;
    let host = HostClient::spawn_or_attach_with_locale(&project, trust, locale)?;
    let list = host
        .call_with_receipt("git.worktree.list", &json!({}))
        .map_err(|error| error.presented())?;
    if options.action == "list" {
        print_list(&list, options.json, locale);
        return Ok(ExitCode::SUCCESS);
    }
    let subject = options.subject.take().unwrap_or_default();
    if options.action == "open" {
        let path = find_openable_path(&list, &subject)?;
        return open(&host, PathBuf::from(path), options.trust, false, locale);
    }
    execute_write(&host, &list, &mut options, subject, locale)
}

fn execute_write(
    host: &HostClient,
    list: &Value,
    options: &mut Options,
    subject: String,
    locale: LocaleContext,
) -> Result<ExitCode, PresentedText> {
    let previous = if let Some(id) = &options.operation_id {
        host.call_with_receipt("git.worktree.operation", &json!({"operationId":id}))
            .map_err(|error| error.presented())?
    } else {
        Value::Null
    };
    options.values["action"] = json!(options.action);
    if options.action == "create" {
        options.values["name"] = json!(subject);
    } else {
        let path = if let Some(path) = match_target(&previous["preview"], &subject) {
            path
        } else {
            find_path(list, &subject, options.action == "restore")?
        };
        options.values["path"] = json!(path);
    }
    let preview = if previous["preview"].is_object() {
        Some(previous["preview"].clone())
    } else {
        preview_operation(host, options, locale)?
    };
    let Some(preview) = preview else {
        return Ok(ExitCode::SUCCESS);
    };
    if previous["result"].is_null() && !confirm(&preview, options.yes, locale)? {
        return Ok(ExitCode::SUCCESS);
    }
    let id = options
        .operation_id
        .clone()
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let request =
        json!({"operationId":id,"intent":options.values,"confirmation":preview["confirmation"]});
    let result = host
        .call_with_receipt("git.worktree.apply", &request)
        .map_err(|error| error.presented())?;
    finish_write(
        host,
        options,
        result,
        &id,
        previous["result"].is_null(),
        locale,
    )
}

fn finish_write(
    host: &HostClient,
    options: &Options,
    mut result: Value,
    id: &str,
    first_open: bool,
    locale: LocaleContext,
) -> Result<ExitCode, PresentedText> {
    let path = result["path"]
        .as_str()
        .ok_or_else(|| UiMessage::new("worktree.invalid_result"))?
        .to_owned();
    if let Some(source) = &options.fork {
        fork(
            host,
            PathBuf::from(&path),
            source,
            id,
            options.trust,
            locale,
        )
        .map_err(|error| {
            UiMessage::new("worktree.open_incomplete")
                .arg("path", path.clone())
                .arg("id", id)
                .arg_message("detail", error.message())
        })?;
        result["session_id"] = json!(id);
    }
    if options.json {
        result["operation_id"] = json!(id);
        println!("{result}");
    } else {
        println!("{path}");
    }
    if (options.action == "restore"
        && std::io::stdout().is_terminal()
        && std::io::stdin().is_terminal()
        && !options.json)
        || options.open
    {
        let fresh = first_open && options.action == "create" && options.fork.is_none();
        return open(host, PathBuf::from(path), options.trust, fresh, locale);
    }
    Ok(ExitCode::SUCCESS)
}

fn fork(
    host: &HostClient,
    path: PathBuf,
    source: &str,
    child: &str,
    trust: bool,
    locale: LocaleContext,
) -> Result<(), PresentedText> {
    let project = Project::new(path);
    let target =
        host.open_project_presented(project.root(), trust_project(&project, trust, locale)?)?;
    host.call_with_receipt(
        "session.fork_worktree",
        &json!({"path":project.root(),"source":source,"child":child}),
    )
    .map_err(|error| error.presented())?;
    target
        .call_with_receipt("session.switch", &json!({"id":child}))
        .map_err(|error| error.presented())?;
    Ok(())
}

fn preview_operation(
    host: &HostClient,
    options: &mut Options,
    locale: LocaleContext,
) -> Result<Option<Value>, PresentedText> {
    let error = match host.call_with_receipt("git.worktree.preview", &options.values) {
        Ok(preview) => return Ok(Some(preview)),
        Err(error) => error.presented(),
    };
    let key = error.message().key;
    if options.action != "restore"
        || options.yes
        || options.json
        || !std::io::stdin().is_terminal()
        || !matches!(
            key.as_str(),
            "worktree.restore_changed"
                | "worktree.branch_in_use"
                | "worktree.branch_missing"
                | "worktree.restore_new_branch"
        )
    {
        return Err(error);
    }
    eprintln!("{}", error.render(locale));
    let allow_tip = key == "worktree.restore_changed";
    let prompt = if allow_tip {
        "worktree.restore_choice_both"
    } else {
        "worktree.restore_choice_historical"
    };
    let branch = read_answer(locale.text(prompt))?;
    if branch.is_empty() && !allow_tip {
        return Ok(None);
    }
    options.values["at_removed_head"] = json!(!branch.is_empty());
    options.values["accept_branch_tip"] = json!(branch.is_empty());
    options.values["branch"] = json!((!branch.is_empty()).then_some(branch));
    host.call_with_receipt("git.worktree.preview", &options.values)
        .map(Some)
        .map_err(|error| error.presented())
}

fn find_path<'a>(list: &'a Value, query: &str, removed: bool) -> Result<&'a str, PresentedText> {
    let paths: Vec<_> = list["trees"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| row["removed"] == removed)
        .filter_map(|row| match_target(row, query))
        .collect();
    match paths.as_slice() {
        [path] => Ok(path),
        [] => Err(UiMessage::new("worktree.not_found").into()),
        _ => Err(UiMessage::new("worktree.ambiguous").into()),
    }
}

fn find_openable_path<'a>(list: &'a Value, query: &str) -> Result<&'a str, PresentedText> {
    let path = find_path(list, query, false)?;
    if list["trees"].as_array().into_iter().flatten().any(|row| {
        row["path"] == path
            && row["removed"] != true
            && row["bare"] != true
            && row["missing"] != true
    }) {
        Ok(path)
    } else {
        Err(UiMessage::new("worktree.missing").into())
    }
}

fn match_target<'a>(row: &'a Value, query: &str) -> Option<&'a str> {
    let path = row["path"].as_str()?;
    let as_path = std::path::Path::new(path);
    let absolute = std::path::absolute(query).ok();
    let canonical = absolute.as_ref().and_then(|path| path.canonicalize().ok());
    let matches = path == query
        || canonical.as_deref().or(absolute.as_deref()) == Some(as_path)
        || as_path.file_name().is_some_and(|name| name == query)
        || row["branch"].as_str() == Some(query);
    matches.then_some(path)
}

pub(super) fn trust_project(
    project: &Project,
    explicit: bool,
    locale: LocaleContext,
) -> Result<bool, PresentedText> {
    if !HostClient::project_needs_trust(project)? {
        return Ok(false);
    }
    if explicit {
        return Ok(true);
    }
    let prompt = locale.render(
        &UiMessage::new("cli.trust_project").arg("path", project.root().display().to_string()),
    );
    if read_yes(&prompt)? {
        Ok(true)
    } else {
        Err(UiMessage::new("host.project_untrusted").into())
    }
}

fn open(
    host: &HostClient,
    path: PathBuf,
    trust: bool,
    fresh: bool,
    locale: LocaleContext,
) -> Result<ExitCode, PresentedText> {
    require_terminal()?;
    let project = Project::new(path);
    let client =
        host.open_project_presented(project.root(), trust_project(&project, trust, locale)?)?;
    if fresh {
        client
            .call_with_receipt("session.new", &json!({}))
            .map_err(|error| error.presented())?;
    }
    clat::tui::run_host_client_with_locale(project, client, locale)
        .map(crate::finish_tui_exit)
        .map_err(|error| error.to_string().into())
}

fn require_terminal() -> Result<(), PresentedText> {
    if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        Ok(())
    } else {
        Err(UiMessage::new("cli.terminal_required").into())
    }
}

fn confirm(preview: &Value, yes: bool, locale: LocaleContext) -> Result<bool, PresentedText> {
    if yes {
        return Ok(true);
    }
    if !std::io::stdin().is_terminal() {
        return Err(UiMessage::new("worktree.confirm_required").into());
    }
    eprintln!(
        "{}",
        locale.render(
            &UiMessage::new("worktree.preview")
                .arg("path", preview["path"].as_str().unwrap_or_default())
                .arg("head", preview["head"].as_str().unwrap_or_default())
                .arg("branch", preview["branch"].as_str().unwrap_or("HEAD"))
        )
    );
    for path in preview["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        eprintln!("  {path}");
    }
    read_yes(locale.text("worktree.confirm"))
}

fn read_yes(prompt: &str) -> Result<bool, PresentedText> {
    if !std::io::stdin().is_terminal() {
        return Ok(false);
    }
    Ok(matches!(read_answer(prompt)?.as_str(), "y" | "Y" | "yes"))
}

fn read_answer(prompt: &str) -> Result<String, PresentedText> {
    eprint!("{prompt} ");
    std::io::stderr()
        .flush()
        .map_err(|error| error.to_string())?;
    let mut answer = String::new();
    std::io::stdin()
        .read_line(&mut answer)
        .map_err(|error| error.to_string())?;
    Ok(answer.trim().to_owned())
}

fn print_list(list: &Value, json: bool, locale: LocaleContext) {
    if json {
        println!("{list}");
        return;
    }
    for row in list["trees"].as_array().into_iter().flatten() {
        let status = if row["removed"] == true {
            "worktree.removed"
        } else if row["missing"] == true {
            "worktree.missing"
        } else if row["current"] == true {
            "worktree.current"
        } else if row["running"] == true {
            "worktree.running"
        } else if row["dirty"] == true {
            "worktree.dirty"
        } else {
            "worktree.available"
        };
        println!(
            "{}\t{}\t{}",
            row["branch"]
                .as_str()
                .or(row["head"].as_str())
                .unwrap_or_default(),
            locale.text(status),
            row["path"].as_str().unwrap_or_default(),
        );
    }
}
