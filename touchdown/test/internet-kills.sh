#!/usr/bin/env bash
# The same as kills.sh, with a server that a hosting company runs somewhere else, over the real internet. What PLACE is says road() in
# common.sh.   internet-kills.sh BIN_DIR OUT_DIR PLACE ROUNDS SEED [WHAT MILLISECONDS]
PLACE=$(realpath "$3") exec bash "$(dirname "$0")/kills.sh" "$1" "$2" "${@:4}"
