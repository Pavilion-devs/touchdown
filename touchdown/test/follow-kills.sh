#!/usr/bin/env bash
# As kills.sh, while the new server's database follows the old one's.   follow-kills.sh BIN_DIR OUT_DIR ROUNDS SEED [WHAT MILLISECONDS]
FOLLOW=yes exec bash "$(dirname "$0")/kills.sh" "$@"
