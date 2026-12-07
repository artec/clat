//! `clat dsh`——DSH web 宿主的终端客户端（D-1 反向桥 → D-2 归一）。
//!
//! 定位（设计档案 `docs/todo/d2-dsh-in-clat-tui.md`）：**替补而非
//! 竞争**——DSH 砍了 TUI，CLAT 补位。D-2 起入口是 CLAT TUI 本体
//!（`clat::tui::run_dsh_mode`，同一 App/事件循环/弹框），本模块只
//! 保留协议与编排层：连接、HTTP client、WS 下行、帧解析、转录装配、
//! backend 任务编排。绝不写 `~/.dsh`（INV-D1）；live 事件渲染借道
//! ReplayEvent 通路（INV-D6 / INV-U4 协议语义零改动）。

pub(crate) mod account;
pub(crate) mod backend;
pub(crate) mod budget;
pub(crate) mod changes;
pub(crate) mod client;
pub(crate) mod commands;
pub(crate) mod connect;
pub(crate) mod credentials;
pub(crate) mod files;
pub(crate) mod frames;
pub(crate) mod jobs;
pub(crate) mod last_session;
pub(crate) mod mcp;
pub(crate) mod mux;
pub(crate) mod plugins;
pub(crate) mod presets;
pub(crate) mod projections;
pub(crate) mod questions;
pub(crate) mod queue;
pub(crate) mod references;
pub(crate) mod schedule;
pub(crate) mod settings;
pub(crate) mod subagents;
pub(crate) mod transcript;
pub(crate) mod workspace;
pub(crate) mod ws;

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use tests::read_http_request as read_test_http_request;

#[cfg(test)]
mod live_tests;
