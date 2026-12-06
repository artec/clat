//! 顶栏工作目录的展示缩短。只改显示字符串，不改项目根。
//!
//! 规则与 grok 的 location chrome 相同：`~`、盘符或 UNC 根之后，
//! 最后两段保持全名，更早的段只留首字符；前导点保留到第一个非点
//! （`.config` → `.c`，`..cache` → `..c`）。字面 `.` / `..` 不动。
//! 前缀后不足三段的路径原样返回。

use std::borrow::Cow;

const KEEP_FULL: usize = 2;
const VERBATIM_UNC: &str = r"\\?\UNC\";

struct Prefix<'a> {
    text: &'a str,
    remainder: &'a str,
    restore_root: bool,
    unc: bool,
    drive_relative: bool,
    sep: char,
    split_backslash: bool,
}

pub(super) fn shorten_location_path(path: &str) -> Cow<'_, str> {
    let prefix = split_prefix(path);
    let parts = components(prefix.remainder, prefix.split_backslash);
    if parts.len() <= KEEP_FULL {
        return Cow::Borrowed(path);
    }
    Cow::Owned(join_shortened(&prefix, &parts))
}

fn components<'a>(remainder: &'a str, split_backslash: bool) -> Vec<&'a str> {
    remainder
        .split(|c| c == '/' || (split_backslash && c == '\\'))
        .filter(|part| !part.is_empty())
        .collect()
}

fn join_shortened(prefix: &Prefix<'_>, parts: &[&str]) -> String {
    let keep_unc_root = usize::from(prefix.unc) * 2;
    let mut out = String::with_capacity(prefix.text.len() + parts.len() * 4);
    out.push_str(prefix.text);
    for (index, part) in parts.iter().enumerate() {
        let attach = (prefix.unc || prefix.drive_relative) && index == 0;
        if prefix.restore_root || (!out.is_empty() && !attach) {
            out.push(prefix.sep);
        }
        if index < keep_unc_root || index + KEEP_FULL >= parts.len() {
            out.push_str(part);
        } else {
            out.push_str(shorten_component(part));
        }
    }
    out
}

/// 前导点加上第一个非点字符。全是点时整段保留，避免 `..` 被看成穿越。
fn shorten_component(component: &str) -> &str {
    let mut end = 0;
    for (index, ch) in component.char_indices() {
        end = index + ch.len_utf8();
        if ch != '.' {
            break;
        }
    }
    component.get(..end).unwrap_or("")
}

fn split_prefix(path: &str) -> Prefix<'_> {
    let windows_drive = is_windows_drive(path);
    let unc = is_unc(path);
    let split_backslash = cfg!(windows)
        || windows_drive
        || path.starts_with(r"\\")
        || (path.contains('\\') && !path.contains('/'));
    let sep = if path.contains('\\') && !path.contains('/') {
        '\\'
    } else {
        '/'
    };
    if tilde_root(path) {
        return prefix("~", path.get(1..).unwrap_or(""), sep, split_backslash);
    }
    if windows_drive {
        let after = path.get(2..).unwrap_or("");
        return Prefix {
            text: path.get(..2).unwrap_or(""),
            remainder: after.trim_start_matches(['/', '\\']),
            restore_root: false,
            unc: false,
            drive_relative: !after.starts_with(['/', '\\']),
            sep,
            split_backslash,
        };
    }
    if unc {
        return unc_prefix(path, sep, split_backslash);
    }
    if path.starts_with('/') || (split_backslash && path.starts_with('\\')) {
        return Prefix {
            text: "",
            remainder: path.trim_start_matches(['/', '\\']),
            restore_root: true,
            unc: false,
            drive_relative: false,
            sep,
            split_backslash,
        };
    }
    Prefix {
        text: "",
        remainder: path,
        restore_root: false,
        unc: false,
        drive_relative: false,
        sep,
        split_backslash,
    }
}

fn prefix<'a>(text: &'a str, rest: &'a str, sep: char, split_backslash: bool) -> Prefix<'a> {
    Prefix {
        text,
        remainder: rest.trim_start_matches(['/', '\\']),
        restore_root: false,
        unc: false,
        drive_relative: false,
        sep,
        split_backslash,
    }
}

fn unc_prefix<'a>(path: &'a str, sep: char, split_backslash: bool) -> Prefix<'a> {
    let verbatim = path
        .get(..VERBATIM_UNC.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(VERBATIM_UNC));
    let text = if verbatim {
        path.get(..VERBATIM_UNC.len()).unwrap_or(VERBATIM_UNC)
    } else if path.starts_with(r"\\") {
        r"\\"
    } else {
        "//"
    };
    Prefix {
        text,
        remainder: path
            .get(text.len()..)
            .unwrap_or("")
            .trim_start_matches(['/', '\\']),
        restore_root: false,
        unc: true,
        drive_relative: false,
        sep,
        split_backslash,
    }
}

fn is_windows_drive(path: &str) -> bool {
    let mut chars = path.chars();
    matches!(chars.next(), Some(ch) if ch.is_ascii_alphabetic()) && chars.next() == Some(':')
}

/// `///foo` 是多出来的斜杠，不是 `//host/share`。
fn is_unc(path: &str) -> bool {
    (path.starts_with(r"\\") || path.starts_with("//"))
        && path
            .as_bytes()
            .get(2)
            .is_some_and(|byte| *byte != b'/' && *byte != b'\\')
}

fn tilde_root(path: &str) -> bool {
    path == "~"
        || path
            .strip_prefix('~')
            .is_some_and(|rest| rest.starts_with(['/', '\\']))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn last_two_components_stay_full_and_earlier_ones_keep_one_letter() {
        assert_eq!(
            shorten_location_path("~/Documents/GitHub/clat").as_ref(),
            "~/D/GitHub/clat"
        );
        assert_eq!(
            shorten_location_path("~/Documents/Archive/Backup/folder/xai").as_ref(),
            "~/D/A/B/folder/xai"
        );
        assert_eq!(
            shorten_location_path("/work/xai/frontend/apps").as_ref(),
            "/w/x/frontend/apps"
        );
        assert_eq!(
            shorten_location_path("foo/bar/baz/qux").as_ref(),
            "f/b/baz/qux"
        );
    }

    #[test]
    fn short_paths_and_roots_stay_unchanged() {
        for path in [
            "",
            "~",
            "~/src",
            "~/src/repo",
            "/work/xai",
            "relative",
            "a/b",
        ] {
            assert_eq!(shorten_location_path(path).as_ref(), path);
        }
    }

    #[test]
    fn dot_directories_keep_the_dot_and_are_not_traversal() {
        assert_eq!(
            shorten_location_path("~/.config/nvim/lua").as_ref(),
            "~/.c/nvim/lua"
        );
        assert_eq!(
            shorten_location_path("/home/user/..cache/project/file").as_ref(),
            "/h/u/..c/project/file"
        );
        assert_eq!(shorten_component("."), ".");
        assert_eq!(shorten_component(".."), "..");
        assert_eq!(shorten_component(".config"), ".c");
        assert_eq!(shorten_component("..cache"), "..c");
        assert_eq!(shorten_component("文档"), "文");
    }

    #[test]
    fn windows_roots_keep_the_drive_or_share() {
        assert_eq!(
            shorten_location_path(r"C:\Users\alice\folder\xai").as_ref(),
            r"C:\U\a\folder\xai"
        );
        assert_eq!(
            shorten_location_path(r"C:foo\bar\baz").as_ref(),
            r"C:f\bar\baz"
        );
        assert_eq!(shorten_location_path(r"C:foo\bar").as_ref(), r"C:foo\bar");
        assert_eq!(
            shorten_location_path(r"\\fileserver\projects\archive\backup\folder\xai").as_ref(),
            r"\\fileserver\projects\a\b\folder\xai"
        );
        assert_eq!(
            shorten_location_path(r"\\server\share\folder\xai").as_ref(),
            r"\\server\share\folder\xai"
        );
        assert_eq!(
            shorten_location_path(r"\\?\UNC\fileserver\projects\archive\folder\xai").as_ref(),
            r"\\?\UNC\fileserver\projects\a\folder\xai"
        );
        assert_eq!(
            shorten_location_path(r"\\fileserver").as_ref(),
            r"\\fileserver"
        );
        assert_eq!(
            shorten_location_path("///foo/bar/baz/qux").as_ref(),
            "/f/b/baz/qux"
        );
    }

    /// Unix 文件名可以包含反斜杠；它不是分隔符。
    #[cfg(not(windows))]
    #[test]
    fn unix_backslash_stays_inside_the_component() {
        assert_eq!(
            shorten_location_path("/work/team\\notes/repo").as_ref(),
            "/w/team\\notes/repo"
        );
    }

    #[test]
    fn header_path_shortens_only_after_the_home_prefix() {
        let home = Path::new("/Users/deng");
        let shown = crate::tui::status::display_project_path_with(
            Path::new("/Users/deng/Documents/GitHub/clat"),
            home,
        );
        assert_eq!(shown, "~/D/GitHub/clat");
        assert_eq!(
            crate::tui::status::display_project_path_with(Path::new("/Users/deng/src/clat"), home),
            "~/src/clat"
        );
        assert_eq!(
            crate::tui::status::display_project_path_with(Path::new("/tmp/a/b/c"), home),
            "/t/a/b/c"
        );
        assert_eq!(
            crate::tui::status::display_project_path_with(Path::new("/Users/dengger/a/b/c"), home),
            "/U/d/a/b/c"
        );
    }
}
