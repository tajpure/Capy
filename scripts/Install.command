#!/bin/sh
set -eu
cd "$(dirname "$0")"
dest="${CAPY_INSTALL_DIR:-$HOME/.local/bin}"
if [ -e "$dest/capy" ] || [ -e "$dest/capyd" ] || [ -e "$dest/Capy.app" ] || [ -e "$dest/CapydMenu.app" ] || [ -e "$dest/CapyShuttle.app" ]; then
  printf 'Replace existing Capy binaries in %s? [y/N] ' "$dest"
  read -r answer
  case "$answer" in y|Y|yes|YES) ;; *) exit 0 ;; esac
fi
exec /bin/sh ./install.sh --setup --offline ./capy.tar.gz
