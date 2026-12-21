#!/bin/sh
set -eu

exec cargo run --quiet --locked -p rumiga-xtask -- commit-policy --message-file "${1:?missing commit message path}"
