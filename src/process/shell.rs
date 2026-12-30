//! 跨平台默认 Shell 解析与 PowerShell UTF-8 安全包装。
//!
//! Windows 优先选择 PowerShell 7+（`pwsh.exe`），支持经 `CLAT_SHELL` /
//! `CLAT_WINDOWS_SHELL` 显式覆盖，缺失时按 `powershell.exe` -> `cmd.exe`
//! 顺序回退；所有 PowerShell 命令统一采用 `-EncodedCommand`（UTF-16LE Base64）
//! 并在前置头中以无副作用方式设置 UTF-8 编码，避免中文路径、引号与 ANSI
//! 代码页错读。

#[cfg(any(windows, test))]
use base64::Engine as _;
use std::ffi::OsString;
#[cfg(any(windows, test))]
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
#[cfg(windows)]
use std::time::{Duration, Instant};

/// `-EncodedCommand` Base64 安全长度阈值（远低于 Win32 32,767 UTF-16 字符硬上限）。
#[cfg(any(windows, test))]
const MAX_ENCODED_COMMAND_CHARS: usize = 28_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ShellKind {
    PosixSh,
    #[cfg(any(windows, test))]
    Pwsh,
    #[cfg(any(windows, test))]
    WindowsPowerShell,
    #[cfg(any(windows, test))]
    Cmd,
}

impl ShellKind {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::PosixSh => "sh",
            #[cfg(any(windows, test))]
            Self::Pwsh => "pwsh",
            #[cfg(any(windows, test))]
            Self::WindowsPowerShell => "powershell",
            #[cfg(any(windows, test))]
            Self::Cmd => "cmd",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ResolvedShell {
    pub kind: ShellKind,
    pub program: OsString,
    pub version: Option<String>,
}

/// Windows Shell 探测所需的只读环境快照，便于跨平台纯函数单测覆盖。
#[cfg(any(windows, test))]
#[derive(Clone, Debug, Default)]
pub(crate) struct WindowsShellEnv {
    pub override_shell: Option<String>,
    pub path_dirs: Vec<PathBuf>,
    pub program_files: Option<PathBuf>,
    pub program_w6432: Option<PathBuf>,
    pub local_app_data: Option<PathBuf>,
    pub user_profile: Option<PathBuf>,
    pub system_root: Option<PathBuf>,
    pub comspec: Option<PathBuf>,
}

#[cfg(windows)]
impl WindowsShellEnv {
    pub(crate) fn from_host() -> Self {
        let override_shell = std::env::var("CLAT_SHELL")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| {
                std::env::var("CLAT_WINDOWS_SHELL")
                    .ok()
                    .filter(|v| !v.trim().is_empty())
            });
        let path_dirs = std::env::var_os("PATH")
            .map(|value| std::env::split_paths(&value).collect())
            .unwrap_or_default();
        Self {
            override_shell,
            path_dirs,
            program_files: env_path("ProgramFiles"),
            program_w6432: env_path("ProgramW6432"),
            local_app_data: env_path("LOCALAPPDATA"),
            user_profile: env_path("USERPROFILE"),
            system_root: env_path("SystemRoot"),
            comspec: env_path("ComSpec"),
        }
    }
}

#[cfg(windows)]
fn env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// 解析当前宿主机的默认执行 Shell（进程级只探测一次）。
pub(crate) fn host_shell() -> &'static ResolvedShell {
    static HOST: OnceLock<ResolvedShell> = OnceLock::new();
    HOST.get_or_init(detect_host_shell)
}

fn detect_host_shell() -> ResolvedShell {
    #[cfg(unix)]
    {
        ResolvedShell {
            kind: ShellKind::PosixSh,
            program: OsString::from("/bin/sh"),
            version: None,
        }
    }
    #[cfg(windows)]
    {
        let env = WindowsShellEnv::from_host();
        let mut resolved = resolve_windows_shell_with(&env, |path| path.is_file());
        if resolved.kind == ShellKind::Pwsh {
            resolved.version = probe_pwsh_version(Path::new(&resolved.program));
        }
        resolved
    }
    #[cfg(not(any(unix, windows)))]
    {
        ResolvedShell {
            kind: ShellKind::PosixSh,
            program: OsString::from("sh"),
            version: None,
        }
    }
}

/// 返回用于模型运行时上下文的不可变平台与默认 Shell 事实。
pub(crate) fn runtime_environment() -> crate::plugins::services::RuntimeEnvironment {
    let shell = host_shell();
    let path_text = shell.program.to_string_lossy().into_owned();
    crate::plugins::services::RuntimeEnvironment {
        os: std::env::consts::OS.to_owned(),
        shell: shell.kind.name().to_owned(),
        shell_path: (!path_text.is_empty()).then_some(path_text),
        shell_version: shell.version.clone(),
        encoding: "utf-8".to_owned(),
    }
}

/// 为当前宿主机默认 Shell 组装最终执行参数。
pub(crate) fn shell_command(command: &str) -> (OsString, Vec<OsString>) {
    build_shell_invocation(host_shell(), command)
}

/// 为开发面板交互终端返回 Windows 候选 Shell（复用同一套安装目录发现逻辑）。
#[cfg(windows)]
pub(crate) fn windows_terminal_shells() -> Vec<String> {
    let env = WindowsShellEnv::from_host();
    windows_terminal_shell_candidates_with(&env, |path| path.is_file())
        .into_iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}

pub(crate) fn build_shell_invocation(
    shell: &ResolvedShell,
    command: &str,
) -> (OsString, Vec<OsString>) {
    match shell.kind {
        ShellKind::PosixSh => (shell.program.clone(), vec!["-c".into(), command.into()]),
        #[cfg(any(windows, test))]
        ShellKind::Cmd => (
            shell.program.clone(),
            vec!["/D".into(), "/C".into(), command.into()],
        ),
        #[cfg(any(windows, test))]
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
            let script = wrap_powershell_utf8(command);
            let encoded = encode_powershell_utf16le_base64(&script);
            if encoded.len() <= MAX_ENCODED_COMMAND_CHARS {
                (
                    shell.program.clone(),
                    vec![
                        "-NoLogo".into(),
                        "-NoProfile".into(),
                        "-NonInteractive".into(),
                        "-EncodedCommand".into(),
                        encoded.into(),
                    ],
                )
            } else {
                (
                    shell.program.clone(),
                    vec![
                        "-NoLogo".into(),
                        "-NoProfile".into(),
                        "-NonInteractive".into(),
                        "-Command".into(),
                        script.into(),
                    ],
                )
            }
        }
    }
}

/// 为 PowerShell 命令注入无副作用 UTF-8 环境头与精确退出码传递尾缀。
/// - GUI / 无控制台管道下 `[Console]::*Encoding` 可能抛 `IOException`，因此单独 `try/catch`；
/// - `$OutputEncoding` 纯内存生效，确保管道到原生命令始终输出无 BOM UTF-8；
/// - 读取类 cmdlet 默认采用 UTF-8（保护 5.1 读 UTF-8 文件不乱码），不改动写入类默认编码；
/// - 尾部在最后一条命令失败（`-not $?`）时透传原生 `$LASTEXITCODE` 或退出码 1。
#[cfg(any(windows, test))]
pub(crate) fn wrap_powershell_utf8(command: &str) -> String {
    format!(
        "$__clat_utf8 = [System.Text.UTF8Encoding]::new($false)\n\
         $OutputEncoding = $__clat_utf8\n\
         try {{ [Console]::InputEncoding = $__clat_utf8 }} catch {{}}\n\
         try {{ [Console]::OutputEncoding = $__clat_utf8 }} catch {{}}\n\
         $PSDefaultParameterValues['Get-Content:Encoding'] = 'utf8'\n\
         $PSDefaultParameterValues['Select-String:Encoding'] = 'utf8'\n\
         $Error.Clear()\n\
         $global:LASTEXITCODE = 0\n\
         {command}\n\
         if (-not $?) {{ if ($null -ne $LASTEXITCODE -and $LASTEXITCODE -ne 0) {{ exit $LASTEXITCODE }}; exit 1 }}"
    )
}

/// PowerShell `-EncodedCommand` 要求的 UTF-16LE + 标准 Base64 编码。
#[cfg(any(windows, test))]
pub(crate) fn encode_powershell_utf16le_base64(script: &str) -> String {
    let mut utf16le = Vec::with_capacity(script.len() * 2);
    for unit in script.encode_utf16() {
        utf16le.extend_from_slice(&unit.to_le_bytes());
    }
    base64::engine::general_purpose::STANDARD.encode(utf16le)
}

#[cfg(any(windows, test))]
pub(crate) fn classify_windows_shell(program: &Path) -> ShellKind {
    let stem = program
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match stem.as_str() {
        "pwsh" => ShellKind::Pwsh,
        "powershell" => ShellKind::WindowsPowerShell,
        "bash" | "sh" | "zsh" | "fish" | "ash" | "dash" => ShellKind::PosixSh,
        _ => ShellKind::Cmd,
    }
}

#[cfg(any(windows, test))]
pub(crate) fn resolve_windows_shell_with<F>(env: &WindowsShellEnv, exists: F) -> ResolvedShell
where
    F: Fn(&Path) -> bool,
{
    if let Some(raw) = env
        .override_shell
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && let Some(found) = resolve_override(raw, env, &exists)
    {
        return ResolvedShell {
            kind: classify_windows_shell(&found),
            program: found.into_os_string(),
            version: None,
        };
    }
    if let Some(pwsh) = find_pwsh(env, &exists) {
        return ResolvedShell {
            kind: ShellKind::Pwsh,
            program: pwsh.into_os_string(),
            version: None,
        };
    }
    if let Some(powershell) = find_windows_powershell(env, &exists) {
        return ResolvedShell {
            kind: ShellKind::WindowsPowerShell,
            program: powershell.into_os_string(),
            version: None,
        };
    }
    let cmd = find_cmd(env, &exists).unwrap_or_else(|| PathBuf::from("cmd.exe"));
    ResolvedShell {
        kind: ShellKind::Cmd,
        program: cmd.into_os_string(),
        version: None,
    }
}

#[cfg(any(windows, test))]
pub(crate) fn windows_terminal_shell_candidates_with<F>(
    env: &WindowsShellEnv,
    exists: F,
) -> Vec<PathBuf>
where
    F: Fn(&Path) -> bool,
{
    let mut out = Vec::new();
    let mut push_unique = |candidate: PathBuf| {
        if !out.iter().any(|existing: &PathBuf| {
            existing
                .to_string_lossy()
                .eq_ignore_ascii_case(&candidate.to_string_lossy())
        }) {
            out.push(candidate);
        }
    };
    if let Some(path) = find_pwsh(env, &exists) {
        push_unique(path);
    }
    if let Some(path) = find_windows_powershell(env, &exists) {
        push_unique(path);
    }
    if let Some(path) = find_cmd(env, &exists) {
        push_unique(path);
    }
    if let Some(path) = find_in_path(env, "bash.exe", &exists) {
        push_unique(path);
    }
    out
}

#[cfg(any(windows, test))]
fn resolve_override<F>(raw: &str, env: &WindowsShellEnv, exists: &F) -> Option<PathBuf>
where
    F: Fn(&Path) -> bool,
{
    let candidate = PathBuf::from(raw);
    if raw.contains('\\') || raw.contains('/') || raw.contains(':') {
        return exists(&candidate).then_some(candidate);
    }
    let lower = raw.to_ascii_lowercase();
    match lower.as_str() {
        "pwsh" | "pwsh.exe" => find_pwsh(env, exists),
        "powershell" | "powershell.exe" => find_windows_powershell(env, exists),
        "cmd" | "cmd.exe" => find_cmd(env, exists).or_else(|| Some(PathBuf::from("cmd.exe"))),
        _ => {
            let exe = if lower.ends_with(".exe") {
                raw.to_owned()
            } else {
                format!("{raw}.exe")
            };
            find_in_path(env, &exe, exists).or_else(|| find_in_path(env, raw, exists))
        }
    }
}

#[cfg(any(windows, test))]
fn find_in_path<F>(env: &WindowsShellEnv, name: &str, exists: &F) -> Option<PathBuf>
where
    F: Fn(&Path) -> bool,
{
    env.path_dirs
        .iter()
        .map(|dir| dir.join(name))
        .find(|path| exists(path))
}

#[cfg(any(windows, test))]
fn find_pwsh<F>(env: &WindowsShellEnv, exists: &F) -> Option<PathBuf>
where
    F: Fn(&Path) -> bool,
{
    if let Some(path) = find_in_path(env, "pwsh.exe", exists) {
        return Some(path);
    }
    let mut fallbacks = Vec::new();
    for root in [&env.program_files, &env.program_w6432]
        .into_iter()
        .flatten()
    {
        fallbacks.push(root.join("PowerShell").join("7").join("pwsh.exe"));
        fallbacks.push(root.join("PowerShell").join("7-preview").join("pwsh.exe"));
    }
    if let Some(local) = &env.local_app_data {
        fallbacks.push(local.join("Microsoft").join("WindowsApps").join("pwsh.exe"));
    }
    if let Some(profile) = &env.user_profile {
        fallbacks.push(profile.join(".dotnet").join("tools").join("pwsh.exe"));
    }
    fallbacks.into_iter().find(|path| exists(path))
}

#[cfg(any(windows, test))]
fn find_windows_powershell<F>(env: &WindowsShellEnv, exists: &F) -> Option<PathBuf>
where
    F: Fn(&Path) -> bool,
{
    if let Some(path) = find_in_path(env, "powershell.exe", exists) {
        return Some(path);
    }
    env.system_root
        .as_ref()
        .map(|root| {
            root.join("System32")
                .join("WindowsPowerShell")
                .join("v1.0")
                .join("powershell.exe")
        })
        .filter(|path| exists(path))
}

#[cfg(any(windows, test))]
fn find_cmd<F>(env: &WindowsShellEnv, exists: &F) -> Option<PathBuf>
where
    F: Fn(&Path) -> bool,
{
    if let Some(comspec) = env.comspec.as_ref().filter(|path| exists(path)) {
        return Some(comspec.clone());
    }
    if let Some(path) = find_in_path(env, "cmd.exe", exists) {
        return Some(path);
    }
    env.system_root
        .as_ref()
        .map(|root| root.join("System32").join("cmd.exe"))
        .filter(|path| exists(path))
}

/// 从 `pwsh --version` 输出（如 `PowerShell 7.7.1`）提取简洁版本号。
#[cfg(any(windows, test))]
pub(crate) fn parse_pwsh_version(stdout: &str) -> Option<String> {
    let line = stdout.lines().find(|line| !line.trim().is_empty())?.trim();
    let token = line
        .strip_prefix("PowerShell")
        .map(str::trim)
        .unwrap_or(line)
        .split_whitespace()
        .next()?;
    if token.is_empty()
        || token.len() > 64
        || !token.as_bytes()[0].is_ascii_digit()
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
    {
        return None;
    }
    Some(token.to_owned())
}

#[cfg(windows)]
fn probe_pwsh_version(program: &Path) -> Option<String> {
    use std::io::Read as _;
    let mut command = std::process::Command::new(program);
    command
        .arg("--version")
        .env("POWERSHELL_TELEMETRY_OPTOUT", "1")
        .env("POWERSHELL_UPDATECHECK", "Off")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let mut child = command.spawn().ok()?;
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let mut buf = Vec::new();
                if let Some(stdout) = child.stdout.take() {
                    let _ = stdout.take(512).read_to_end(&mut buf);
                }
                let text = String::from_utf8_lossy(&buf);
                return parse_pwsh_version(&text);
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(15));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_env() -> WindowsShellEnv {
        WindowsShellEnv {
            override_shell: None,
            path_dirs: vec![PathBuf::from("C:/Windows/System32")],
            program_files: Some(PathBuf::from("C:/Program Files")),
            program_w6432: Some(PathBuf::from("C:/Program Files")),
            local_app_data: Some(PathBuf::from("C:/Users/dev/AppData/Local")),
            user_profile: Some(PathBuf::from("C:/Users/dev")),
            system_root: Some(PathBuf::from("C:/Windows")),
            comspec: Some(PathBuf::from("C:/Windows/System32/cmd.exe")),
        }
    }

    #[test]
    fn windows_shell_prefers_pwsh_even_outside_path_then_falls_back_cleanly() {
        let env = fixture_env();
        let pwsh_std = PathBuf::from("C:/Program Files/PowerShell/7/pwsh.exe");
        let ps51 = PathBuf::from("C:/Windows/System32/WindowsPowerShell/v1.0/powershell.exe");
        let cmd = PathBuf::from("C:/Windows/System32/cmd.exe");

        // 1. PATH 里没有 pwsh，但标准目录存在 pwsh 7 → 必须选中 pwsh 7，绝不降级 5.1。
        let chosen = resolve_windows_shell_with(&env, |p| p == pwsh_std || p == ps51 || p == cmd);
        assert_eq!(chosen.kind, ShellKind::Pwsh);
        assert_eq!(PathBuf::from(&chosen.program), pwsh_std);

        // 2. pwsh 不存在但 5.1 存在 → 回退 WindowsPowerShell。
        let fallback_ps = resolve_windows_shell_with(&env, |p| p == ps51 || p == cmd);
        assert_eq!(fallback_ps.kind, ShellKind::WindowsPowerShell);
        assert_eq!(PathBuf::from(&fallback_ps.program), ps51);

        // 3. 两者均不存在 → 回退 cmd.exe。
        let fallback_cmd = resolve_windows_shell_with(&env, |p| p == cmd);
        assert_eq!(fallback_cmd.kind, ShellKind::Cmd);
        assert_eq!(PathBuf::from(&fallback_cmd.program), cmd);
    }

    #[test]
    fn windows_shell_override_respects_explicit_path_and_name_and_ignores_missing() {
        let mut env = fixture_env();
        let custom_pwsh = PathBuf::from("D:/Tools/pwsh-7.7.1/pwsh.exe");
        env.override_shell = Some(custom_pwsh.to_string_lossy().into_owned());
        let chosen = resolve_windows_shell_with(&env, |p| p == custom_pwsh);
        assert_eq!(chosen.kind, ShellKind::Pwsh);
        assert_eq!(PathBuf::from(&chosen.program), custom_pwsh);

        // 显式要求 cmd 时，即使存在 pwsh 也尊重用户覆盖。
        let pwsh_std = PathBuf::from("C:/Program Files/PowerShell/7/pwsh.exe");
        let cmd = PathBuf::from("C:/Windows/System32/cmd.exe");
        env.override_shell = Some("cmd".into());
        let forced_cmd = resolve_windows_shell_with(&env, |p| p == pwsh_std || p == cmd);
        assert_eq!(forced_cmd.kind, ShellKind::Cmd);
        assert_eq!(PathBuf::from(&forced_cmd.program), cmd);

        // 覆盖路径不存在时自动回退到探测结果，不阻塞命令执行。
        env.override_shell = Some("Z:/missing/pwsh.exe".into());
        let recovered = resolve_windows_shell_with(&env, |p| p == pwsh_std);
        assert_eq!(recovered.kind, ShellKind::Pwsh);
        assert_eq!(PathBuf::from(&recovered.program), pwsh_std);
    }

    #[test]
    fn powershell_invocation_uses_ascii_encoded_command_preserving_chinese_paths_and_exit_code() {
        let shell = ResolvedShell {
            kind: ShellKind::Pwsh,
            program: OsString::from("C:/Program Files/PowerShell/7/pwsh.exe"),
            version: Some("7.7.1".into()),
        };
        let cmd = r#"& "target\debug\火花家教.exe" --check "中文 参数""#;
        let (program, args) = build_shell_invocation(&shell, cmd);
        assert_eq!(program, shell.program);
        assert_eq!(args[0], "-NoLogo");
        assert_eq!(args[1], "-NoProfile");
        assert_eq!(args[2], "-NonInteractive");
        assert_eq!(args[3], "-EncodedCommand");
        let encoded = args[4].to_str().expect("ASCII base64");
        assert!(
            encoded
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=')),
            "EncodedCommand must contain pure Base64 ASCII to survive Win32/sandbox quoting"
        );
        // 解码回 UTF-16LE 验证中文路径、UTF-8 编码头与退出码尾缀 100% 保真。
        let raw = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .expect("valid base64");
        let (pairs, rem) = raw.as_chunks::<2>();
        assert!(rem.is_empty());
        let units: Vec<u16> = pairs.iter().map(|&pair| u16::from_le_bytes(pair)).collect();
        let decoded = String::from_utf16(&units).expect("valid utf-16le");
        assert!(decoded.contains("火花家教.exe"));
        assert!(decoded.contains("UTF8Encoding"));
        assert!(decoded.contains("try { [Console]::OutputEncoding = $__clat_utf8 } catch {}"));
        assert!(decoded.contains("$LASTEXITCODE"));
    }

    #[test]
    fn oversized_powershell_command_falls_back_to_command_flag() {
        let shell = ResolvedShell {
            kind: ShellKind::Pwsh,
            program: OsString::from("pwsh.exe"),
            version: None,
        };
        let huge = "Write-Output '".to_owned() + &"a".repeat(15_000) + "'";
        let (_, args) = build_shell_invocation(&shell, &huge);
        assert_eq!(args[3], "-Command");
        assert!(args[4].to_string_lossy().contains(&huge));
    }

    #[test]
    fn terminal_candidates_discover_standard_pwsh_and_deduplicate() {
        let mut env = fixture_env();
        let pwsh_std = PathBuf::from("C:/Program Files/PowerShell/7/pwsh.exe");
        let cmd = PathBuf::from("C:/Windows/System32/cmd.exe");
        env.path_dirs
            .push(PathBuf::from("C:/Program Files/Git/bin"));
        let bash = PathBuf::from("C:/Program Files/Git/bin/bash.exe");
        let found = windows_terminal_shell_candidates_with(&env, |p| {
            p == pwsh_std || p == cmd || p == bash
        });
        assert_eq!(found, vec![pwsh_std, cmd, bash]);
    }

    #[test]
    fn parse_pwsh_version_extracts_clean_semver_and_rejects_noise() {
        assert_eq!(
            parse_pwsh_version("PowerShell 7.7.1\r\n"),
            Some("7.7.1".into())
        );
        assert_eq!(
            parse_pwsh_version("PowerShell 7.5.0-preview.3\n"),
            Some("7.5.0-preview.3".into())
        );
        assert_eq!(parse_pwsh_version("error: failed"), None);
        assert_eq!(parse_pwsh_version(""), None);
    }
}
