#!/usr/bin/env bash
# 期货小镇一键启动脚本
set -e
cd "$(dirname "$0")"

BIN="rust-server/target/release/futures-town-server"
if [ ! -x "$BIN" ]; then
  echo "首次运行：编译 Rust 后端（约需几分钟）…"
  (cd rust-server && cargo build --release)
fi

echo "启动期货小镇： http://localhost:${PORT:-8080}"
echo "按 Ctrl+C 停止"
exec "$BIN"
