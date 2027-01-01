#!/bin/sh
# Собирает ядро страницы. Готовый файл лежит в репозитории: чтобы собрать
# сервер, ни эта команда, ни цель wasm32 не нужны.
# Один раз: rustup target add wasm32-unknown-unknown
set -e
cd "$(dirname "$0")/.."
export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS="--cfg getrandom_backend=\"custom\" --remap-path-prefix=$HOME=~"
cargo build --profile web -p tanks-web --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/web/tanks_web.wasm web/page/core.wasm
wc -c web/page/core.wasm
