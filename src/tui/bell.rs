use super::*;

/// 提醒铃（2026-08-19，AFK 场景：对话结束/需要批准时人可能不在屏
/// 前）。run 结束（用户主动取消除外）、权限与 ask 弹框打开时响一声。
///
/// 四种模式：
/// - `Sound`（默认，2026-08-21）：系统播放器放一段提示音——macOS
///   `afplay` 放桌面版设置里选中的系统声音（默认 `Funk.aiff`，
///   `-v 2.0` 略放大），Linux 依次试 `paplay`/`aplay`，Windows 走
///   PowerShell SoundPlayer 播放桌面版设置里选中的内置 WAV（默认
///   `Chime.wav`）。零音频依赖（cpal 在 Linux 要 ALSA 头文件，会破坏
///   "Rust 工具链是唯一要求"）；播放器或声音文件不存在时**回落 BEL**；
///   共享偏好为 `off` 时与桌面版一起静音；
/// - `Terminal`（BEL `\x07`）：声音由终端模拟器决定——应用只能触发，
///   换音效去终端设置改（iTerm2/Warp 等支持自选铃声音效文件）；
/// - `Off`（`CLAT_NO_BELL=1`）：静音；
/// - `Command`（`CLAT_BELL_COMMAND="..."`）：任意 shell 命令（macOS
///   `afplay ~/Sounds/ding.aiff`、Linux `paplay ding.ogg`），完全自定
///   义。后台执行、stdio 全断开、失败静默——提醒是尽力而为，绝不影
///   响主流程。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum BellMode {
    Sound,
    Off,
    Command(String),
}

/// 环境变量 → 模式（纯函数，测试从这里推导）。默认 `Sound`。
pub(super) fn bell_mode_from_env(no_bell: Option<String>, command: Option<String>) -> BellMode {
    let silenced = no_bell
        .map(|value| matches!(value.trim(), "1" | "true" | "yes" | "on"))
        .unwrap_or(false);
    if silenced {
        return BellMode::Off;
    }
    match command {
        Some(command) if !command.trim().is_empty() => BellMode::Command(command),
        _ => BellMode::Sound,
    }
}

/// App 构造入口的铃模式：生产 = 纯环境语义（见 [`bell_mode_from_env`]）。
/// 测试构建在**两个铃环境变量都缺席**时默认 `Off`——BELL-HOST-1 之后
/// attached `prompt.settled` 结算也会响铃，快照/单元测试驱动真实事件
/// 序列时不得在开发机上真实放音（afplay/paplay）或向 stdout 写 BEL；
/// 需要断言响铃的测试显式注入 `BellMode::Command`（受控无声 marker）。
pub(super) fn bell_for_app_build(no_bell: Option<String>, command: Option<String>) -> BellMode {
    #[cfg(test)]
    if no_bell.is_none() && command.is_none() {
        return BellMode::Off;
    }
    bell_mode_from_env(no_bell, command)
}

pub(super) const SOUND_OFF: &str = "off";
const SOUND_PREFERENCE_KEY: &str = "notificationSound";

pub(super) fn default_sound() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "Funk"
    }
    #[cfg(target_os = "windows")]
    {
        "Chime"
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        "Funk"
    }
}

pub(super) fn completion_sound_path(
    terminal_prefs: Option<&std::path::Path>,
) -> Option<std::path::PathBuf> {
    terminal_prefs
        .and_then(|path| path.parent())
        .map(|dir| dir.join("notifications.json"))
        .or_else(|| clat_core::client_ports::presentation::notification_preferences_path().ok())
}

// 调用方（tui.rs 的共享完成音/系统音测试）都是 macos/windows 门控：
// Linux 测试构建编译不出任何调用方，裸 `#[cfg(test)]` 会 dead_code
// （2026-12-30 release-box-r1 clippy 腿，-D dead_code）。
#[cfg(all(test, any(target_os = "macos", windows)))]
pub(super) fn load_completion_sound(path: Option<&std::path::Path>) -> String {
    parse_saved_sound(saved_sound_name(path).as_deref())
}

/// 铃探针 marker 命令（测试专用）：必须与生产 `ring_bell` 的平台执行
/// 器说同一种话——Windows 走 `cmd.exe /D /C`（642d8711），`printf`/
/// 单引号是 sh 语法 cmd 不认（2026-12-30 run 52709226009 Windows 腿
/// 10 个铃测试全红）；其余平台走 `sh -c`。引号按各自 shell 的规则。
#[cfg(test)]
pub(super) fn bell_marker_command(marker: &std::path::Path) -> String {
    let path = marker.to_string_lossy();
    if cfg!(windows) {
        // cmd：' $ ` 不是元字符，双引号包住空格即可；echo 是内建。
        format!("echo bell>> \"{path}\"")
    } else {
        // sh：单引号防展开，路径里的单引号用 '"'"' 转义。
        format!("printf bell >> '{}'", path.replace('\'', "'\"'\"'"))
    }
}

fn saved_sound_name(path: Option<&std::path::Path>) -> Option<String> {
    path.and_then(|path| {
        clat_core::client_ports::presentation::load_ui_preferences(path)
            .ok()
            .and_then(|value| {
                value
                    .get(SOUND_PREFERENCE_KEY)
                    .and_then(|item| item.as_str())
                    .map(str::to_owned)
            })
    })
}

pub(super) fn resolve_ring_sound(shared: Option<&str>, legacy: Option<&str>) -> String {
    parse_saved_sound(shared.or(legacy))
}

pub(super) fn load_completion_sound_for_ring(path: Option<&std::path::Path>) -> String {
    let shared = saved_sound_name(path);
    let legacy = crate::upgrade::discovery::desktop_preferences_path();
    resolve_ring_sound(
        shared.as_deref(),
        saved_sound_name(legacy.as_deref()).as_deref(),
    )
}

fn parse_saved_sound(value: Option<&str>) -> String {
    match value {
        Some(sound) if sound == SOUND_OFF => SOUND_OFF.to_owned(),
        Some(sound) if is_known_sound(sound) => sound.to_owned(),
        _ => default_sound().to_owned(),
    }
}

fn is_safe_sound_name(name: &str) -> bool {
    let trimmed = name.trim();
    !trimmed.is_empty()
        && trimmed == name
        && !trimmed.contains('/')
        && !trimmed.contains('\\')
        && !trimmed.contains("..")
}

fn is_known_sound(sound: &str) -> bool {
    is_safe_sound_name(sound) && available_sounds().iter().any(|item| item == sound)
}

fn available_sounds() -> Vec<String> {
    #[cfg(target_os = "macos")]
    {
        discover_macos_sounds()
    }
    #[cfg(target_os = "windows")]
    {
        WINDOWS_SOUNDS
            .iter()
            .map(|sound| sound.name.to_owned())
            .collect()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        vec![default_sound().to_owned()]
    }
}

#[cfg(target_os = "macos")]
fn discover_macos_sounds() -> Vec<String> {
    let mut names = std::collections::BTreeSet::new();
    if let Ok(entries) = std::fs::read_dir("/System/Library/Sounds") {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(ext) = path.extension().and_then(|ext| ext.to_str()) else {
                continue;
            };
            if !matches!(
                ext.to_ascii_lowercase().as_str(),
                "aiff" | "aifc" | "wav" | "caf" | "m4a"
            ) {
                continue;
            }
            if let Some(stem) = path.file_stem().and_then(|stem| stem.to_str())
                && is_safe_sound_name(stem)
                && stem != SOUND_OFF
            {
                names.insert(stem.to_owned());
            }
        }
    }
    if names.is_empty() {
        names.insert(default_sound().to_owned());
    }
    names.into_iter().collect()
}

/// 平台提示音（系统播放器；macOS 用桌面版所选系统声音，Windows
/// 播放桌面版所选内置 WAV。零新依赖）。
/// 返回 `(程序, 参数)`；播放器对应的声音文件不存在（或平台未适配）
/// 时返回 `None`——调用方回落 BEL。提示是尽力而为。
pub(super) fn playback_command(name: &str) -> Option<(std::path::PathBuf, Vec<String>)> {
    if !is_safe_sound_name(name) || name == SOUND_OFF {
        return None;
    }
    #[cfg(target_os = "macos")]
    {
        let path = resolve_macos_sound(name)?;
        Some((
            std::path::PathBuf::from("afplay"),
            vec!["-v".into(), "2.0".into(), path],
        ))
    }
    #[cfg(target_os = "linux")]
    {
        let _ = name;
        let exists = |path: &str| std::path::Path::new(path).exists();
        // freedktop 主题音优先（paplay）；ALSA 样例 wav 兜底（aplay）。
        let ogg = "/usr/share/sounds/freedesktop/stereo/complete.oga";
        if exists(ogg) {
            return Some((std::path::PathBuf::from("paplay"), vec![ogg.into()]));
        }
        let wav = "/usr/share/sounds/alsa/Front_Center.wav";
        if exists(wav) {
            return Some((std::path::PathBuf::from("aplay"), vec![wav.into()]));
        }
        None
    }
    #[cfg(target_os = "windows")]
    {
        let exists = |path: &str| std::path::Path::new(path).exists();
        let sound = bundled_windows_sound(name)?;
        let path = materialize_windows_sound(sound.name)?;
        let wav = path.display().to_string().replace('\'', "''");
        let program = windows_sound_shell(&exists);
        Some((
            program,
            vec![
                "-NoLogo".into(),
                "-NoProfile".into(),
                "-Command".into(),
                format!("(New-Object System.Media.SoundPlayer '{wav}').PlaySync()"),
            ],
        ))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = name;
        None
    }
}

#[cfg(target_os = "macos")]
fn resolve_macos_sound(name: &str) -> Option<String> {
    // Funk：比 iTerm 默认 Boop 长且低沉；`-v 2.0` 略放大（>1.0 是
    // 放大区间，截断失真由用户经 CLAT_BELL_COMMAND 自调）。
    macos_sound_file(name).or_else(|| macos_sound_file(default_sound()))
}

#[cfg(target_os = "macos")]
fn macos_sound_file(name: &str) -> Option<String> {
    let Ok(entries) = std::fs::read_dir("/System/Library/Sounds") else {
        return None;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(ext) = path.extension().and_then(|ext| ext.to_str()) else {
            continue;
        };
        if matches!(
            ext.to_ascii_lowercase().as_str(),
            "aiff" | "aifc" | "wav" | "caf" | "m4a"
        ) && path.file_stem().and_then(|stem| stem.to_str()) == Some(name)
        {
            return Some(path.display().to_string());
        }
    }
    None
}

#[cfg(any(test, target_os = "windows"))]
struct BundledSound {
    name: &'static str,
    file_name: &'static str,
    bytes: &'static [u8],
}

#[cfg(any(test, target_os = "windows"))]
const WINDOWS_SOUNDS: &[BundledSound] = &[
    BundledSound {
        name: "Chime",
        file_name: "Chime.wav",
        bytes: include_bytes!("../../desktop/sounds/Chime.wav"),
    },
    BundledSound {
        name: "Glass",
        file_name: "Glass.wav",
        bytes: include_bytes!("../../desktop/sounds/Glass.wav"),
    },
    BundledSound {
        name: "Bell",
        file_name: "Bell.wav",
        bytes: include_bytes!("../../desktop/sounds/Bell.wav"),
    },
    BundledSound {
        name: "Pop",
        file_name: "Pop.wav",
        bytes: include_bytes!("../../desktop/sounds/Pop.wav"),
    },
    BundledSound {
        name: "Guitar",
        file_name: "Guitar.wav",
        bytes: include_bytes!("../../desktop/sounds/Guitar.wav"),
    },
];

#[cfg(any(test, target_os = "windows"))]
fn bundled_windows_sound(name: &str) -> Option<&'static BundledSound> {
    WINDOWS_SOUNDS.iter().find(|sound| sound.name == name)
}

#[cfg(any(test, target_os = "windows"))]
pub(super) fn materialize_windows_sound(sound_name: &str) -> Option<std::path::PathBuf> {
    let sound = bundled_windows_sound(sound_name)?;
    let dir = std::env::temp_dir().join("clat-sounds");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(sound.file_name);
    let needs_write = match std::fs::read(&path) {
        Ok(existing) => existing != sound.bytes,
        Err(_) => true,
    };
    if needs_write {
        std::fs::write(&path, sound.bytes).ok()?;
    }
    Some(path)
}

#[cfg(test)]
pub(super) fn windows_sound_bytes(name: &str) -> Option<&'static [u8]> {
    bundled_windows_sound(name).map(|sound| sound.bytes)
}

#[cfg(target_os = "windows")]
fn windows_sound_shell(exists: &impl Fn(&str) -> bool) -> std::path::PathBuf {
    for candidate in [
        "C:\\Program Files\\PowerShell\\7\\pwsh.exe",
        "C:\\Program Files\\PowerShell\\7-preview\\pwsh.exe",
    ] {
        if exists(candidate) {
            return std::path::PathBuf::from(candidate);
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let pwsh = dir.join("pwsh.exe");
            if pwsh.is_file() {
                return pwsh;
            }
        }
    }
    std::path::PathBuf::from("powershell")
}

/// 响一声。BEL 直写 stdout：raw 模式只改输入侧，模拟器收到 BEL 按
/// 自己的铃设置发声（或视觉闪铃）。声音/命令模式 detached spawn
/// （不 wait、不接管 stdio）。
pub(super) fn ring_bell(mode: &BellMode, sound_prefs: Option<&std::path::Path>) {
    match mode {
        BellMode::Off => {}
        BellMode::Command(command) => {
            #[cfg(target_os = "windows")]
            {
                // cmd.exe 不吃 std 的 CRT 风格引号转义：含空格/引号的
                // 命令被包一层引号、内层变 `\"`，cmd 剥首尾引号后重定向
                // 路径残缺，命令静默不执行（stdio 全断，无迹可查——
                // 2026-12-30 run 52715971796 Windows 腿铃测试二连红）。
                // 整条命令经 raw_arg 原样入命令行，/C 吃掉余下整行；
                // /D /C 无空格引号，arg() 与 raw 同形。
                use std::os::windows::process::CommandExt;
                spawn_detached_and_reap(
                    std::process::Command::new("cmd.exe")
                        .arg("/D")
                        .arg("/C")
                        .raw_arg(command),
                );
            }
            #[cfg(not(target_os = "windows"))]
            spawn_detached_and_reap(std::process::Command::new("sh").arg("-c").arg(command));
        }
        BellMode::Sound => {
            let selected = load_completion_sound_for_ring(sound_prefs);
            if selected == SOUND_OFF {
                return;
            }
            match playback_command(&selected) {
                Some((program, args)) => spawn_detached_and_reap(
                    std::process::Command::new(program.display().to_string()).args(args),
                ),
                // 播放器/声音不可用：回落终端铃（用户侧仍可换终端音效）。
                None => {
                    let _ = write!(stdout(), "\x07");
                    let _ = stdout().flush();
                }
            }
        }
    }
}

/// detached spawn + 专属收割线程。Child drop 是 detach 不是 reap：不
/// wait 的话每次响铃留一个僵尸到进程退出（对抗审计 2026-08-19）。提
/// 醒命令都是短命进程，一个收割线程足够。spawn 失败静默（提醒尽力
/// 而为）。调用方自备 Command（cmd.exe 需 raw_arg 透传，见上）。
fn spawn_detached_and_reap(spawn: &mut std::process::Command) {
    if let Ok(mut child) = spawn
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}
