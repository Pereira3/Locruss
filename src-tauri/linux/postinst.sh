#!/bin/sh
# After Locruss is installed from the .deb: where the system restricts sandboxes by profile
# (Ubuntu 24.04 and later), put Locruss's profile in place. Older systems cannot read such a
# profile and do not need one, so there it is left out. Nothing here may fail the installation.
src=/usr/share/locruss/apparmor/locruss
dst=/etc/apparmor.d/locruss
case "${1:-configure}" in
  configure)
    if [ -f "$src" ] && [ -f /etc/apparmor.d/abi/4.0 ] && command -v apparmor_parser >/dev/null 2>&1 \
      && apparmor_parser --skip-kernel-load --skip-cache "$src" >/dev/null 2>&1; then
      cp "$src" "$dst" && chmod 644 "$dst" && apparmor_parser --replace "$dst" >/dev/null 2>&1
    fi
    ;;
esac
exit 0
