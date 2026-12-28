# Helpers for the "Linux check" workflow (sourced by its steps).

# A step reports what it finds and goes on: one command failing does not end it. (A step that
# must fail says so itself, with `exit 1`.)
set +e +o pipefail

# note "title": what is piped in becomes a note on the run, which can be read on the run's page.
note() {
  local m
  m="$(head -c 3500)"
  m="${m//'%'/'%25'}"
  m="${m//$'\r'/}"
  m="${m//$'\n'/'%0A'}"
  echo "::notice title=$1::${m:-(nothing)}"
}

# latest_asset owner/repo 'regex': the download address of the newest release file with that name.
latest_asset() {
  curl -fsSL -H "Authorization: Bearer $GITHUB_TOKEN" "https://api.github.com/repos/$1/releases/latest" \
    | jq -r --arg re "$2" '[.assets[] | select(.name | test($re))][0].browser_download_url // empty'
}

# missing_libs folder: the libraries the programs and libraries in a folder need and this system lacks.
missing_libs() {
  find "$1" -type f \( -perm -u+x -o -name "*.so*" \) -print0 2>/dev/null \
    | LD_LIBRARY_PATH="$1:${2:-}" xargs -0 -r -n 20 ldd 2>/dev/null | grep "not found" | sed 's/^\s*//' | sort -u
}
