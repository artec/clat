use super::*;
pub(super) fn choices() -> Vec<String> {
    let mut result = Vec::new();
    #[cfg(unix)]
    {
        if let Ok(shell) = std::env::var("SHELL")
            && Path::new(&shell).is_absolute()
            && Path::new(&shell).is_file()
        {
            result.push(shell);
        }
        for shell in [
            "/bin/zsh",
            "/bin/bash",
            "/bin/sh",
            "/usr/bin/fish",
            "/usr/local/bin/fish",
            "/opt/homebrew/bin/fish",
        ] {
            if Path::new(shell).is_file() && !result.iter().any(|r| r == shell) {
                result.push(shell.into());
            }
        }
    }
    #[cfg(windows)]
    {
        // 复用进程层的 Windows Shell 发现逻辑（含 Program Files 下的 PowerShell 7 兜底），
        // 保证开发面板终端与模型执行工具对 pwsh 7 的发现一致。
        result.extend(crate::process::windows_terminal_shells());
    }
    result
}
pub(super) fn args(shell: &str) -> Vec<String> {
    let name = Path::new(shell)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    if matches!(name.as_str(), "powershell" | "pwsh") {
        vec!["-NoLogo".into()]
    } else if name == "cmd" {
        Vec::new()
    } else {
        vec!["-l".into()]
    }
}
