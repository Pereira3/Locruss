#!/bin/sh
# After Locruss is removed (not when it is only updated): take its sandbox profile away again.
dst=/etc/apparmor.d/locruss
case "${1:-remove}" in
  remove | purge)
    if [ -f "$dst" ]; then
      command -v apparmor_parser >/dev/null 2>&1 && apparmor_parser --remove "$dst" >/dev/null 2>&1
      rm -f "$dst"
    fi
    ;;
esac
exit 0
