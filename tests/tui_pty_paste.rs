//! PASTE-1 的真实终端入口验证（AG-DOGFOOD-4，P3）。
//!
//! 在真实 PTY（libc::openpty）里驱动真实 `clat standalone` 二进制：
//! 发送 bracketed-paste 字节序列（终端把粘贴换行发为 `\r`），经
//! 内核 tty 行规程（raw 模式）→ crossterm 事件解析（`Event::Paste`）→
//! TUI 生产管线，断言草稿渲染把段落放在**不同的物理行**。
//!
//! ratatui 可以把同一行文字拆成多次输出。按各段独有标记前的绝对游标定位
//! 读取物理行号，同时验证两个段间换行与中间的空行。
//!
//! GUI 桌面终端（Terminal.app/iTerm2 等）的真实 Cmd+V 剪贴板粘贴不在
//! 自动化范围内（需要实体剪贴板与人工按键），见执行报告的 NOT_RUN
//! 与人工验收步骤。

#![cfg(unix)]

#[path = "common/tui_pty.rs"]
mod tui_pty;

use tui_pty::{Fixture, RENDER_WAIT, find, spawn_clat_on_pty_sized, trust};

/// Crossterm positions changed cell runs with CUP. An SGR change or a
/// horizontal move on the same row cannot satisfy the paragraph assertion.
fn marker_row(bytes: &[u8], marker: &str) -> Option<usize> {
    let end = find(bytes, marker.as_bytes())?;
    let prefix = &bytes[..end];
    prefix.windows(2).enumerate().rev().find_map(|(i, start)| {
        if start != b"\x1b[" {
            return None;
        }
        let sequence = &prefix[i + 2..];
        let n = sequence.iter().position(|b| (0x40..=0x7e).contains(b))?;
        if sequence[n] != b'H' {
            return None;
        }
        let params = std::str::from_utf8(&sequence[..n]).ok()?;
        params.split(';').next()?.parse().ok()
    })
}

/// 真实 PTY + 真实二进制 + bracketed-paste 字节：段落必须落在不同物理行。
#[test]
fn real_pty_bracketed_paste_keeps_paragraphs_on_separate_rows() {
    let fixture = Fixture::new();
    let session = spawn_clat_on_pty_sized(&fixture.home, &fixture.project, 80, 24);
    trust(&session);

    // 3) 终端粘贴字节（xterm/Terminal.app 在 bracketed paste 中把换行
    //    发为 \r）：三段文本 + 一个空行。
    session.send_bytes(
        "\x1b[200~①AG4 pty first\r②second paragraph\r\r③third tail\x1b[201~".as_bytes(),
    );
    let buffer = session.wait_for_output(
        |buffer| {
            let first = marker_row(buffer, "①")?;
            let second = marker_row(buffer, "②")?;
            let third = marker_row(buffer, "③")?;
            assert_eq!(second, first + 1, "first paragraph break");
            assert_eq!(
                third,
                second + 2,
                "empty paragraph between second and third"
            );
            Some(buffer.to_vec())
        },
        RENDER_WAIT,
        "pasted paragraph markers",
    );
    // 顺带钉住提交安全：粘贴本身绝不能触发发送（无 run 启动迹象）。
    assert!(
        find(&buffer, b"turn 1").is_none(),
        "paste must never submit the draft"
    );
}
