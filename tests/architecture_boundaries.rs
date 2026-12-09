use std::fs;
use std::path::{Path, PathBuf};

fn rust_sources(root: &Path) -> Vec<PathBuf> {
    fn visit(directory: &Path, files: &mut Vec<PathBuf>) {
        let mut entries = fs::read_dir(directory)
            .unwrap_or_else(|error| panic!("read {}: {error}", directory.display()))
            .map(|entry| entry.expect("read source entry").path())
            .collect::<Vec<_>>();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                visit(&path, files);
            } else if path.extension().and_then(|extension| extension.to_str()) == Some("rs") {
                files.push(path);
            }
        }
    }

    let mut files = Vec::new();
    visit(&root.join("src"), &mut files);
    files
}

/// Whether a source is nested under one specific first-level `src/` tree.
/// This keeps discovery automatic for future nested modules without relying
/// on a hand-maintained file list.
fn is_under_src_dir(path: &Path, directory: &str) -> bool {
    path.ancestors().any(|ancestor| {
        ancestor.file_name().and_then(|name| name.to_str()) == Some(directory)
            && ancestor
                .parent()
                .and_then(|parent| parent.file_name())
                .and_then(|name| name.to_str())
                == Some("src")
    })
}

fn is_src_root_file(path: &Path, file: &str) -> bool {
    path.file_name().and_then(|name| name.to_str()) == Some(file)
        && path
            .parent()
            .and_then(|parent| parent.file_name())
            .and_then(|name| name.to_str())
            == Some("src")
}

/// The CLAT TUI shell family (`tui*.rs` / `src/tui/`).
fn is_clat_tui_frontend(path: &Path) -> bool {
    let name = path.file_name().and_then(|name| name.to_str());
    is_src_root_file(path, "tui.rs")
        || (name.is_some_and(|name| name.starts_with("tui_"))
            && path
                .parent()
                .and_then(|parent| parent.file_name())
                .and_then(|name| name.to_str())
                == Some("src"))
        || is_under_src_dir(path, "tui")
}

/// Terminal clients are the CLAT TUI shell plus the DSH protocol/backend
/// tree that feeds that shell.
fn is_terminal_frontend(path: &Path) -> bool {
    is_clat_tui_frontend(path) || is_under_src_dir(path, "dsh")
}

/// Every local client of the Application boundary. `main.rs` stays a
/// composition root; these modules own presentation/transport only.
///
/// The CLI command family (`src/cli/`) belongs here too: it is wired into the
/// root binary package through `#[path]` attributes in `src/main.rs` and is
/// absent from the `clat-core` module tree (`src/core.rs`), so it is a client
/// of the Application facade rather than core code. The Cargo graph already
/// makes a core→frontend edge impossible; this classification keeps the
/// source-level guard aligned with that physics.
fn is_local_frontend(path: &Path) -> bool {
    is_terminal_frontend(path)
        || is_src_root_file(path, "exec.rs")
        || is_under_src_dir(path, "exec")
        || is_src_root_file(path, "serve.rs")
        || is_under_src_dir(path, "serve")
        || is_under_src_dir(path, "cli")
}

fn relative<'a>(root: &'a Path, path: &'a Path) -> &'a Path {
    path.strip_prefix(root)
        .expect("source under repository root")
}

fn without_line_comments(source: &str) -> String {
    source
        .lines()
        .map(|line| line.split_once("//").map_or(line, |(code, _)| code))
        .collect::<Vec<_>>()
        .join("\n")
}

fn internal_owner_violation(source: &str) -> Option<&'static str> {
    let code = without_line_comments(source);
    let identifiers = code
        .split(|character: char| !(character.is_ascii_alphanumeric() || character == '_'))
        .filter(|identifier| !identifier.is_empty())
        .collect::<Vec<_>>();
    [
        "ControlStorage",
        "SessionService",
        "TrustedProjectComposition",
        "ProjectPorts",
        "RunContextSnapshot",
        "RunExecutionEngine",
        "WaitingRunExecution",
        "RunAdmission",
        "AdmittedRun",
        "PreparedRun",
        "PendingRunContext",
        "composition",
        "run_admission",
        "run_context",
        "run_execution",
        "use_cases",
        "control_storage",
    ]
    .into_iter()
    .find(|forbidden| identifiers.contains(forbidden))
}

/// Every Rust source below src is classified automatically. lib.rs and
/// main.rs are composition roots; TUI/DSH/exec/serve/CLI are local clients;
/// every other source is core, including newly added nested plugin/provider
/// files.
#[test]
fn core_modules_do_not_depend_on_local_frontend_code() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sources = rust_sources(root);
    let mut checked = 0;
    for path in sources {
        let name = path.file_name().and_then(|name| name.to_str());
        if is_local_frontend(&path) || matches!(name, Some("lib.rs" | "core.rs" | "main.rs")) {
            continue;
        }
        checked += 1;
        let source = fs::read_to_string(&path)
            .map(|s| s.replace("\r\n", "\n"))
            .expect("read core source");
        let relative = relative(root, &path).display();
        for forbidden in [
            "crate::tui",
            "crate::dsh",
            "crate::exec",
            "crate::serve",
            "ratatui",
            "crossterm",
        ] {
            assert!(
                !source.contains(forbidden),
                "core module {relative} must not reference frontend token `{forbidden}`"
            );
        }
    }
    assert!(checked > 0, "architecture guard discovered no core sources");
}

/// Local clients consume use cases, DTOs, and events. Internal storage,
/// session, composition, context, and execution owners are not client ports;
/// naming any of them from a frontend is a semantic boundary violation even
/// if someone later loosens Rust visibility.
#[test]
fn local_frontends_do_not_reach_internal_core_owners() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let frontends = rust_sources(root)
        .into_iter()
        .filter(|path| is_local_frontend(path))
        .collect::<Vec<_>>();
    for (family, discovered) in [
        (
            "TUI",
            frontends.iter().any(|path| is_clat_tui_frontend(path)),
        ),
        (
            "DSH",
            frontends.iter().any(|path| is_under_src_dir(path, "dsh")),
        ),
        (
            "exec",
            frontends
                .iter()
                .any(|path| is_src_root_file(path, "exec.rs") || is_under_src_dir(path, "exec")),
        ),
        (
            "serve",
            frontends
                .iter()
                .any(|path| is_src_root_file(path, "serve.rs") || is_under_src_dir(path, "serve")),
        ),
        (
            "CLI",
            frontends.iter().any(|path| is_under_src_dir(path, "cli")),
        ),
    ] {
        assert!(
            discovered,
            "architecture guard failed to discover the {family} frontend family"
        );
    }
    for path in frontends {
        let source = fs::read_to_string(&path)
            .map(|s| s.replace("\r\n", "\n"))
            .expect("read frontend source");
        let code = without_line_comments(&source);
        let relative = relative(root, &path).display();
        assert!(
            internal_owner_violation(&code).is_none(),
            "local frontend {relative} must use the Application facade, not internal owner `{}`",
            internal_owner_violation(&code).expect("checked violation")
        );
    }
}

#[test]
fn internal_owner_guard_rejects_aliases_and_glob_imports() {
    assert_eq!(
        internal_owner_violation("use crate::application::run_execution as execution;"),
        Some("run_execution")
    );
    assert_eq!(
        internal_owner_violation("use crate::control_storage::*;"),
        Some("control_storage")
    );
    assert_eq!(
        internal_owner_violation("use crate::session::use_cases::*;"),
        Some("use_cases")
    );
    assert_eq!(
        internal_owner_violation("use crate::control_storage::control_error as err;"),
        Some("control_storage")
    );
    assert_eq!(
        internal_owner_violation("use crate::{control_storage::*};"),
        Some("control_storage")
    );
    assert_eq!(
        internal_owner_violation("use crate::{application::run_context as context};"),
        Some("run_context")
    );
    assert_eq!(
        internal_owner_violation("use crate::application::{run_context::*};"),
        Some("run_context")
    );
    assert_eq!(
        internal_owner_violation("use crate::{application::{run_execution as execution}};"),
        Some("run_execution")
    );
    assert_eq!(
        internal_owner_violation("use crate::application::DshWorkspaceFile;"),
        None
    );
}

/// The crate root may re-export supported facade/domain contracts, but
/// internal owners must remain impossible for downstream callers to name.
#[test]
fn crate_root_does_not_export_internal_core_owners() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source = ["src/lib.rs", "src/core.rs", "src/client_ports.rs"]
        .map(|path| {
            fs::read_to_string(root.join(path))
                .map(|s| s.replace("\r\n", "\n"))
                .expect("read crate boundary")
        })
        .join("\n");
    for statement in source.split(';') {
        let compact = statement.split_whitespace().collect::<String>();
        let reexports = compact.contains("pubuse") || compact.contains("pub(crate)use");
        for owner in [
            "ControlStorage",
            "SessionService",
            "TrustedProjectComposition",
            "ProjectPorts",
            "RunContextSnapshot",
            "RunExecutionEngine",
            "WaitingRunExecution",
            "RunAdmission",
            "AdmittedRun",
            "PreparedRun",
            "PendingRunContext",
        ] {
            assert!(
                !(reexports && compact.contains(owner)),
                "src/lib.rs must not expose internal owner `{owner}` through `{compact}`"
            );
        }
        assert!(
            compact != "pubmoddsh" && compact != "pub(crate)moddsh",
            "the DSH client implementation is frontend-internal, not a library API"
        );
        assert!(
            compact != "pubmodcontrol_storage" && compact != "pub(crate)modcontrol_storage",
            "the control-storage implementation must stay behind Application/domain DTOs"
        );
    }
}

/// The composition root may expose the frontend module itself, but it must not
/// re-export frontend types at crate root: that would let core code hide a TUI
/// dependency behind `crate::SomeType`.
#[test]
fn crate_root_does_not_reexport_terminal_frontend_types() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source = fs::read_to_string(root.join("src/lib.rs"))
        .map(|s| s.replace("\r\n", "\n"))
        .expect("read crate root");
    for statement in source.split(';') {
        let compact = statement.split_whitespace().collect::<String>();
        let reexports = compact.contains("pubuse") || compact.contains("pub(crate)use");
        assert!(
            !(reexports && compact.contains("tui")),
            "src/lib.rs must not hide a frontend dependency behind `{compact}`"
        );
    }
}

fn workspace_metadata(root: &Path) -> serde_json::Value {
    let output = std::process::Command::new("cargo")
        .args([
            "metadata",
            "--no-deps",
            "--format-version",
            "1",
            "--offline",
        ])
        .current_dir(root)
        .output()
        .expect("cargo metadata");
    assert!(output.status.success(), "metadata failed");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn workspace_enforces_terminal_dependency_direction_and_single_binary() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let metadata = workspace_metadata(root);
    let packages = metadata["packages"].as_array().unwrap();
    let core = packages.iter().find(|p| p["name"] == "clat-core").unwrap();
    let app = packages.iter().find(|p| p["name"] == "clat").unwrap();
    assert_eq!(
        core["version"], app["version"],
        "core/client version must be bumped together"
    );
    for forbidden in ["clat", "ratatui", "crossterm", "arboard"] {
        assert!(
            !core["dependencies"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["name"] == forbidden),
            "core must not depend on {forbidden}"
        );
    }
    assert!(
        app["dependencies"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["name"] == "clat-core")
    );
    for package in [core, app] {
        assert!(
            metadata["workspace_default_members"]
                .as_array()
                .unwrap()
                .contains(&package["id"]),
            "default cargo gates must test every product crate"
        );
    }
    let bins = [core, app]
        .into_iter()
        .flat_map(|p| p["targets"].as_array().unwrap())
        .filter(|t| {
            t["kind"]
                .as_array()
                .unwrap()
                .iter()
                .any(|kind| kind == "bin")
        })
        .collect::<Vec<_>>();
    assert_eq!(bins.len(), 1);
    assert_eq!(bins[0]["name"], "clat");
}

#[test]
fn desktop_is_an_optional_native_client_with_no_business_writer() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let metadata = workspace_metadata(root);
    let packages = metadata["packages"].as_array().unwrap();
    let desktop = packages
        .iter()
        .find(|p| p["name"] == "clat-desktop")
        .unwrap();
    let core = packages.iter().find(|p| p["name"] == "clat-core").unwrap();
    assert_eq!(desktop["version"], core["version"]);
    assert!(
        !metadata["workspace_default_members"]
            .as_array()
            .unwrap()
            .contains(&desktop["id"])
    );
    assert!(
        !core["dependencies"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["name"].as_str().unwrap().starts_with("tauri"))
    );
    assert!(
        !desktop["dependencies"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["name"] == "clat")
    );
    for entry in fs::read_dir(root.join("desktop/src")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "rs") {
            let source = fs::read_to_string(&path).unwrap();
            for forbidden in [
                "TrustedProjectApplication",
                "BootstrapApplication",
                "std::process::Command",
                "clat_core::application",
                "clat_core::session",
            ] {
                // Narrow recorded deviation (2026-11-21, notification-sound
                // batch): notification audio playback is frontend-local UX
                // I/O — the layering rules scope core-owned spawning to
                // model/MCP subprocesses. `notification_sounds.rs` is the
                // single sanctioned home (detached, null stdio, reaped);
                // every other desktop file keeps the blanket ban.
                if forbidden == "std::process::Command"
                    && path
                        .file_name()
                        .is_some_and(|name| name == "notification_sounds.rs")
                {
                    continue;
                }
                assert!(
                    !source.contains(forbidden),
                    "{} bypasses client ports via {forbidden}",
                    path.display()
                );
            }
        }
    }
}

#[test]
fn runtime_projection_vocabulary_has_one_catalog_home() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let catalog = fs::read_to_string(root.join("src/session/catalog/run_events.rs"))
        .map(|s| s.replace("\r\n", "\n"))
        .unwrap();
    for tag in [
        "run_started",
        "model_requested",
        "steering_applied",
        "run_failed",
    ] {
        assert!(catalog.contains(&format!("=> \"{tag}\";")));
    }
    for path in ["src/wire/mod.rs", "src/session/recorder.rs"] {
        let source = fs::read_to_string(root.join(path))
            .map(|s| s.replace("\r\n", "\n"))
            .unwrap();
        let source = source.split("\n#[cfg(test)]").next().unwrap();
        assert!(
            source.contains("catalog::run_event_seats!"),
            "{path} bypasses catalog"
        );
        assert!(
            !source.contains("RunEvent::ModelRequested"),
            "{path} reintroduced projection mirror"
        );
    }
}

/// Production TUI and DSH modules own presentation, while literal colors belong to the theme.
#[test]
fn frontend_styles_come_from_the_theme_module() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for path in rust_sources(root) {
        let rel = path.strip_prefix(root).unwrap();
        if !(rel == Path::new("src/tui.rs")
            || rel.starts_with("src/tui")
            || rel.starts_with("src/dsh"))
            || rel == Path::new("src/tui/theme.rs")
            || rel.starts_with("src/tui/theme")
            || rel.components().any(|c| {
                c.as_os_str().to_string_lossy().ends_with("tests")
                    || c.as_os_str().to_string_lossy().ends_with("tests.rs")
            })
        {
            continue;
        }
        let name = rel.display();
        let source = fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
        let mut lines = source.lines().enumerate().peekable();
        while let Some((index, line)) = lines.next() {
            if line.starts_with("#[cfg(")
                && (line == "#[cfg(test)]" || line.starts_with("#[cfg(all(test,"))
                && lines
                    .peek()
                    .is_some_and(|(_, next)| next.starts_with("mod ") && next.ends_with('{'))
            {
                // Rustfmt places the module's closing brace at column zero.
                // Resume scanning afterwards, including production items below tests.
                lines.by_ref().find(|(_, l)| *l == "}");
                continue;
            }
            assert!(
                !line.contains("Color::"),
                "{name}:{} must use theme styles",
                index + 1
            );
        }
    }
}

/// INV-U1 锚：D-1 的独立 dsh 壳必须保持拆除——dsh 渲染只经 CLAT App
/// 本体，任何"再起一个 dsh 专属 UI"都是回归。
#[test]
fn the_dsh_standalone_shell_stays_dismantled() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(
        !root.join("src/dsh/app.rs").exists(),
        "INV-U1: src/dsh/app.rs must stay deleted — dsh renders through the CLAT App"
    );
}

/// Frontends may hold public DTOs and implement ports, but must not reach into
/// private core modules or construct, persist, or spawn business capabilities.
#[test]
fn terminal_frontend_has_no_core_assembly_or_persistence_entrypoints() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let frontends = rust_sources(root)
        .into_iter()
        .filter(|path| is_terminal_frontend(path))
        .collect::<Vec<_>>();
    // dsh 前端无 CLAT 运行时可装配——但同样不得引用核心装配面。
    assert!(frontends.iter().any(|path| is_clat_tui_frontend(path)));
    assert!(frontends.iter().any(|path| is_under_src_dir(path, "dsh")));
    for path in frontends {
        let source = fs::read_to_string(&path)
            .map(|s| s.replace("\r\n", "\n"))
            .expect("read frontend source");
        let relative = relative(root, &path).display();
        for forbidden in [
            "crate::storage",
            "crate::providers",
            "crate::native_tools",
            "crate::mcp",
            "crate::run",
            "crate::tool",
            "Storage::",
            "ProviderRuntime",
            "ToolRegistry",
            "mcp::client",
            "Run::new",
            "register_native_",
            "register_mcp_",
            "fetch_deepseek_balance",
            "fetch_glm_quota",
            "build_model(",
        ] {
            assert!(
                !source.contains(forbidden),
                "frontend module {relative} must not contain core token `{forbidden}`"
            );
        }
    }
}

/// Agent command execution has one core spawn seam. Tools and run/application
/// orchestration may call ProcessService but must never grow a second direct
/// Command/PTY implementation; sandbox functional probes are routed through
/// the same process module too.
#[test]
fn agent_command_spawning_is_owned_only_by_process_service() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for name in [
        "src/native_tools.rs",
        "src/plugins/process.rs",
        "src/plugins/process/terminal.rs",
        "src/plugins/process/observation/mod.rs",
        "src/plugins/language_intelligence.rs",
        "src/language_intelligence.rs",
        "src/application/run_lifecycle.rs",
        "src/run/mod.rs",
        "src/sandbox.rs",
    ] {
        let source = fs::read_to_string(root.join(name))
            .map(|s| s.replace("\r\n", "\n"))
            .expect("read source");
        for forbidden in [
            "std::process::Command::new",
            ".group_spawn()",
            "native_pty_system()",
        ] {
            assert!(
                !source.contains(forbidden),
                "{name} must route agent command spawning through ProcessService, found `{forbidden}`"
            );
        }
    }
    let owner = fs::read_to_string(root.join("src/process/mod.rs"))
        .map(|s| s.replace("\r\n", "\n"))
        .expect("process service");
    assert!(owner.contains(".group_spawn()"));
    for path in rust_sources(root) {
        let relative = path
            .strip_prefix(root)
            .expect("source path")
            .to_string_lossy();
        if path == root.join("src/process/mod.rs") || relative.contains("tests") {
            continue;
        }
        let source = fs::read_to_string(&path)
            .map(|text| text.replace("\r\n", "\n"))
            .expect("read source");
        assert!(
            !source.contains(".group_spawn()"),
            "{relative} must use process::spawn_group so Windows children do not open a console"
        );
    }
    let pty_owner = fs::read_to_string(root.join("src/process/terminal.rs"))
        .map(|s| s.replace("\r\n", "\n"))
        .expect("process-owned PTY implementation");
    assert!(owner.contains("mod terminal;"));
    assert!(owner.contains("terminal::open_pty("));
    assert!(pty_owner.contains("native_pty_system()"));
}

/// Slash command semantics live in the `core.commands` registry
/// (docs/todo/commands-core.md, INV-C1): frontends reach commands only
/// through `TrustedProjectApplication::dispatch_command` and render the
/// outcome. The production prefix of the terminal frontend files must not
/// contain command-name match arms (the dispatch shape `"/model" =>` or
/// `"/new" |`). Merely *mentioning* a command in a dialog title or status
/// text (e.g. " /model " or "run /model first") is a presentation reference
/// and stays legal — adding a command must not touch any frontend.
#[test]
fn terminal_frontend_does_not_own_slash_command_dispatch() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    // 只约束 CLAT TUI 家族：dsh 模式按设计档案 §5 自有命令映射（对
    // DSH API），不经 `core.commands`（那是 CLAT 运行时的命令语义源）。
    let frontends = rust_sources(root)
        .into_iter()
        .filter(|path| is_clat_tui_frontend(path))
        .collect::<Vec<_>>();
    assert!(
        frontends
            .iter()
            .any(|path| is_src_root_file(path, "tui.rs")),
        "architecture guard failed to discover the CLAT TUI shell"
    );
    let commands = [
        "model",
        "help",
        "mcp",
        "compact",
        "resume",
        "new",
        "clear",
        "perm",
        "permission",
        "rename",
        "quit",
        "exit",
    ];
    let mut checked = 0;
    for path in frontends {
        let source = fs::read_to_string(&path)
            .map(|s| s.replace("\r\n", "\n"))
            .expect("read frontend source");
        let production = source.split("\n#[cfg(test)]").next().unwrap_or("");
        let relative = relative(root, &path).display();
        checked += 1;
        for name in commands {
            for dispatch_shape in [format!("\"/{name}\" =>"), format!("\"/{name}\" |")] {
                assert!(
                    !production.contains(&dispatch_shape),
                    "{relative} production code must not dispatch `/{name}` itself — \
                     route it through TrustedProjectApplication::dispatch_command"
                );
            }
        }
    }
    assert!(
        checked > 0,
        "architecture guard discovered no frontend sources"
    );
}

#[test]
fn plg6_plugin_manager_uses_only_host_ports_and_catalog_vocabulary() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let ui = fs::read_to_string(root.join("src/tui/plugins/mod.rs"))
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert!(
        ui.contains("PluginReviewTicket"),
        "plugin UI must use the core-owned review port"
    );
    for needle in [
        "PackageStore",
        "Market::load",
        "accept_capabilities: true",
        "Command::new",
        "dispatch_command(\"/plugin",
    ] {
        assert!(!ui.contains(needle), "UI boundary violation: {needle}");
    }
    for path in rust_sources(&root)
        .into_iter()
        .filter(|path| is_clat_tui_frontend(path))
    {
        let source = fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
        let source = without_line_comments(source.split("#[cfg(test)]").next().unwrap_or_default());
        if path
            .parent()
            .is_some_and(|dir| dir.ends_with("tui/plugins"))
        {
            for forbidden in [
                "PackageStore",
                "Market::load",
                "accept_capabilities: true",
                "Command::new",
            ] {
                assert!(
                    !source.contains(forbidden),
                    "plugin UI boundary violation in {}: {forbidden}",
                    path.display()
                );
            }
        }
        assert!(
            !source.contains("\"/plugin\""),
            "plugin command dispatched outside catalog: {}",
            path.display()
        );
    }
    let declarations = rust_sources(&root)
        .into_iter()
        .filter(|path| {
            let source = fs::read_to_string(path).unwrap().replace("\r\n", "\n");
            source.contains("&[\"plugin\"]") && is_under_src_dir(path, "plugins")
        })
        .count();
    assert_eq!(
        declarations, 1,
        "plugin vocabulary must have one registry home"
    );
}

/// Every `include_bytes!` target is compiled byte-for-byte. Without a
/// `-text` or `text eol=lf` attribute, `core.autocrlf` rewrites it on Windows
/// checkouts and the binary embeds different bytes per platform (2026-08-22
/// snapshots, 2026-08-24 market signatures, 2026-11-23 web assets).
#[test]
fn include_bytes_targets_are_line_ending_pinned() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    // Outside a git work tree (a source archive) no checkout can rewrite
    // line endings, so there is nothing to pin. Inside one, a failing git is
    // a broken guard, not a pass.
    if !root.join(".git").exists() {
        return;
    }
    let sources = git_bytes(root, &["ls-files", "-z", "--", "*.rs"]);
    let sources = String::from_utf8_lossy(&sources);
    let mut targets = std::collections::BTreeSet::new();
    for source in sources.split('\0').filter(|source| !source.is_empty()) {
        let text = fs::read_to_string(root.join(source))
            .map(|text| text.replace("\r\n", "\n"))
            .unwrap();
        for literal in include_bytes_literals(&text) {
            if let Some(target) = include_bytes_target(root, source, &literal) {
                targets.insert(target);
            }
        }
    }
    assert!(!targets.is_empty(), "no include_bytes! targets found");
    let tracked = git_bytes(root, &["ls-files", "-z"]);
    let tracked = String::from_utf8_lossy(&tracked);
    let untracked: Vec<&str> = targets
        .iter()
        .map(String::as_str)
        .filter(|target| !tracked.split('\0').any(|file| file == *target))
        .collect();
    let paths = targets
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("\0");
    let attributes = git_with_stdin(
        root,
        &["check-attr", "-z", "--stdin", "text", "eol"],
        &paths,
    );
    let attributes = String::from_utf8_lossy(&attributes);
    // `check-attr -z` prints (path, attribute, value) triples.
    let records: Vec<&str> = attributes.split('\0').collect();
    let mut unpinned = Vec::new();
    for target in &targets {
        let pinned = records.as_chunks::<3>().0.iter().any(|record| {
            record[0] == target.as_str()
                && ((record[1] == "text" && record[2] == "unset")
                    || (record[1] == "eol" && record[2] == "lf"))
        });
        if !pinned {
            unpinned.push(target.as_str());
        }
    }
    assert!(
        unpinned.is_empty(),
        "include_bytes! targets without a -text / text eol=lf attribute in .gitattributes:\n{}",
        unpinned.join("\n")
    );
    assert!(
        untracked.is_empty(),
        "include_bytes! targets that are not tracked:\n{}",
        untracked.join("\n")
    );
}

/// Runs git in `root` and returns its stdout; a failing git fails the guard.
fn git_bytes(root: &Path, arguments: &[&str]) -> Vec<u8> {
    let output = std::process::Command::new("git")
        .current_dir(root)
        .args(arguments)
        .output()
        .expect("launch git");
    assert!(
        output.status.success(),
        "git {arguments:?} failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    output.stdout
}

/// Runs git in `root` with NUL-separated `input` on stdin.
fn git_with_stdin(root: &Path, arguments: &[&str], input: &str) -> Vec<u8> {
    use std::io::Write as _;
    use std::process::Stdio;
    let mut child = std::process::Command::new("git")
        .current_dir(root)
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("launch git");
    child
        .stdin
        .take()
        .expect("git stdin")
        .write_all(input.as_bytes())
        .expect("feed git stdin");
    let output = child.wait_with_output().expect("git exits");
    assert!(
        output.status.success(),
        "git {arguments:?} failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    output.stdout
}

/// String-literal arguments of every `include_bytes!` call in `source`.
fn include_bytes_literals(source: &str) -> Vec<String> {
    // Split so this file's own source never matches the needle it scans for.
    let needle = concat!("include", "_bytes", "!(");
    let mut literals = Vec::new();
    let mut rest = source;
    while let Some(at) = rest.find(needle) {
        // The needle already ends in `(`; what follows is the literal.
        rest = &rest[at + needle.len()..];
        let Some(body) = rest.trim_start().strip_prefix('"') else {
            continue;
        };
        let mut literal = Vec::new();
        let mut bytes = body.bytes();
        while let Some(byte) = bytes.next() {
            match byte {
                b'"' => break,
                b'\\' => literal.push(bytes.next().unwrap_or(b'\\')),
                _ => literal.push(byte),
            }
        }
        if !literal.is_empty() {
            literals.push(String::from_utf8_lossy(&literal).into_owned());
        }
    }
    literals
}

/// Resolves an `include_bytes!` literal against its source file. `None` when
/// it leaves the repository: this repository's attributes cannot pin it.
fn include_bytes_target(root: &Path, source: &str, literal: &str) -> Option<String> {
    let path = root.join(source).parent()?.join(literal);
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            std::path::Component::CurDir => {}
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
        .strip_prefix(root)
        .ok()?
        .to_str()
        .map(|target| target.replace('\\', "/"))
}
