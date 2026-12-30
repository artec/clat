#!/usr/bin/env bash
# atlink 钉定的本地管家：查状态 / 一键采纳 / 回钉。
#
# 背景：crates/core 以路径依赖引用同级 atlink 仓库，clat 用两枚钉子锁定它——
# atlink.rev（提交 SHA，CI 检出用）+ Cargo.lock（版本，--locked 校验用）。
# atlink 前进而 clat 未采纳时，本地 --locked 构建会拒绝（2026-12-19 v2.5.4
# 发布即困于此）。本脚本把检查与修复收敛成一条命令；atlink 检出里的
# post-commit 钩子会在版本号前进时提醒来此处理。
#
# 用法：
#   scripts/atlink.sh status        查看钉定状态（退出码非 0 = 有失配）
#   scripts/atlink.sh adopt [REV]   采纳本地 atlink HEAD（或指定提交）：
#                                   atlink.rev 与 Cargo.lock 同批更新，
#                                   改动留在工作区，负责人审查后提交
#   scripts/atlink.sh realign       本地 atlink 切回钉定提交（不更新钉）
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
dest=$(cd "$root/.." && pwd)/atlink
pin_file="$root/atlink.rev"

pin=$(tr -d '[:space:]' < "$pin_file")
[ -n "$pin" ] || { echo "atlink.rev 为空" >&2; exit 1; }

lock_version() {
    local target="${1:-atlink-client}"
    awk -v target="$target" '/^\[\[package\]\]$/{p=0} $0 == "name = \"" target "\"" {p=1; next} p && /^version = "/{split($0,a,"\""); print a[2]; exit}' "$root/Cargo.lock"
}
sibling_version() {
    awk '/^\[/{p=($0=="[workspace.package]")} p && /^version *=/ {split($0,a,"\""); print a[2]; exit}' "$dest/Cargo.toml"
}
require_sibling() {
    [ -d "$dest/.git" ] || { echo "未找到同级 atlink 检出：$dest" >&2; exit 1; }
}
refresh_lock() {
    if (cd "$root" && cargo metadata --format-version 1 --offline >/dev/null 2>&1); then
        return 0
    fi
    (cd "$root" && cargo metadata --format-version 1 >/dev/null)
}
verify_locked() {
    if ! (cd "$root" && cargo metadata --locked --format-version 1 --offline >/dev/null 2>&1); then
        (cd "$root" && cargo metadata --locked --format-version 1 >/dev/null)
    fi
}

case "${1:-status}" in
status)
    require_sibling
    head=$(git -C "$dest" rev-parse HEAD)
    lv_core=$(lock_version atlink-core)
    lv_client=$(lock_version atlink-client)
    sv=$(sibling_version)
    echo "钉定提交：${pin:0:8}（Cargo.lock 记录 atlink-core ${lv_core} / atlink-client ${lv_client}）"
    echo "本地 HEAD：${head:0:8}（workspace 版本 ${sv}）"
    if [ -n "$(git -C "$dest" status --porcelain)" ]; then
        echo "⚠️  atlink 工作区不干净——先处理未提交的改动再看钉定。" >&2
        exit 1
    fi
    if [ "$head" != "$pin" ] && git -C "$dest" merge-base --is-ancestor "$pin" "$head" 2>/dev/null; then
        echo "⚠️  本地 atlink 领先于钉。采纳：scripts/atlink.sh adopt；回钉：scripts/atlink.sh realign" >&2
        exit 1
    fi
    if [ "$head" != "$pin" ]; then
        echo "⚠️  本地 atlink 不在钉的后代上（分叉或落后）。排查：git -C ../atlink log --oneline ${pin:0:8}..HEAD" >&2
        exit 1
    fi
    if [ "$lv_core" != "$sv" ] || [ "$lv_client" != "$sv" ]; then
        echo "⚠️  Cargo.lock 记录 (core=${lv_core}, client=${lv_client}) ≠ 钉定树版本 ${sv}：请运行 scripts/atlink.sh adopt 重新生成。" >&2
        exit 1
    fi
    echo "✓ 已对齐"
    ;;
adopt)
    require_sibling
    if [ -n "$(git -C "$dest" status --porcelain)" ]; then
        echo "atlink 工作区不干净，拒绝把未提交状态钉进来。先在 atlink 提交。" >&2
        exit 1
    fi
    current_head=$(git -C "$dest" rev-parse HEAD)
    raw_rev=${2:-$current_head}
    if ! rev=$(git -C "$dest" rev-parse --verify "${raw_rev}^{commit}" 2>/dev/null); then
        echo "指定提交在 $dest 中不存在：$raw_rev" >&2
        exit 1
    fi
    backup_dir=$(mktemp -d "${TMPDIR:-/tmp}/atlink-adopt.XXXXXXXX")
    cp "$pin_file" "$backup_dir/atlink.rev"
    cp "$root/Cargo.lock" "$backup_dir/Cargo.lock"
    restore_backup() {
        cp "$backup_dir/atlink.rev" "$pin_file"
        cp "$backup_dir/Cargo.lock" "$root/Cargo.lock"
    }
    cleanup_backup() {
        rm -rf "$backup_dir"
    }
    trap cleanup_backup EXIT
    echo "$rev" > "$pin_file"
    if [ "$rev" != "$current_head" ]; then
        if ! bash "$root/scripts/checkout-atlink.sh"; then
            restore_backup
            echo "切换同级 atlink 失败，已回滚 atlink.rev 与 Cargo.lock。" >&2
            exit 1
        fi
    fi
    if ! refresh_lock || ! verify_locked; then
        restore_backup
        echo "Cargo 解析或锁定校验失败，已回滚 atlink.rev 与 Cargo.lock。" >&2
        exit 1
    fi
    echo "✓ atlink.rev -> ${rev:0:8}，Cargo.lock 已对齐（atlink-core $(lock_version atlink-core) / atlink-client $(lock_version atlink-client)）："
    git -C "$root" --no-pager diff --stat -- atlink.rev Cargo.lock
    echo "改动留在工作区，负责人审查后提交（atlink.rev 与 Cargo.lock 必须同批）。"
    ;;
realign)
    bash "$root/scripts/checkout-atlink.sh"
    echo "✓ 本地 atlink 已切回钉定提交 ${pin:0:8}"
    ;;
*)
    echo "用法：scripts/atlink.sh status | adopt [REV] | realign" >&2
    exit 1
    ;;
esac
