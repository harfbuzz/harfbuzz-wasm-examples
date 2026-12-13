#!/bin/sh
set -eu
cd "$(dirname "$0")/crate"
wasm-pack build --target web --out-dir ../harfrust-wasm-pkg
