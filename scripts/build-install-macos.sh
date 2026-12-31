#!/usr/bin/env bash
set -euo pipefail

APP_NAME="Cockpit Tools"
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
INSTALL_DIR="${INSTALL_DIR:-/Applications}"
CLI_INSTALL_DIR="${CLI_INSTALL_DIR:-}"
SIGN_IDENTITY="${SIGN_IDENTITY:-}"
SKIP_INSTALL="${SKIP_INSTALL:-0}"
AUTO_INSTALL_DEPS="${AUTO_INSTALL_DEPS:-1}"
LAUNCH_APP="${LAUNCH_APP:-1}"

log() {
  printf '\n==> %s\n' "$*"
}

die() {
  printf 'Error: %s\n' "$*" >&2
  exit 1
}

have() {
  command -v "$1" >/dev/null 2>&1
}

load_common_paths() {
  if [[ -f "$HOME/.cargo/env" ]]; then
    # rustup writes this file and it is safe to source repeatedly.
    # shellcheck disable=SC1091
    . "$HOME/.cargo/env"
  fi

  if [[ -x /opt/homebrew/bin/brew ]]; then
    eval "$(/opt/homebrew/bin/brew shellenv)"
  elif [[ -x /usr/local/bin/brew ]]; then
    eval "$(/usr/local/bin/brew shellenv)"
  fi
}

ensure_xcode() {
  local xcode_app="/Applications/Xcode.app"
  local xcode_dev="$xcode_app/Contents/Developer"

  if [[ ! -d "$xcode_dev" ]]; then
    local alt_xcode=""
    alt_xcode="$(mdfind "kMDItemCFBundleIdentifier == 'com.apple.dt.Xcode'" 2>/dev/null | head -n 1 || true)"
    if [[ -n "$alt_xcode" && -d "$alt_xcode/Contents/Developer" ]]; then
      xcode_app="$alt_xcode"
      xcode_dev="$alt_xcode/Contents/Developer"
    else
      die "Xcode is not installed.
Building Cockpit Tools on macOS requires full Xcode to compile native Swift packages (MacosNativeMenuSwift).
Please install Xcode from the Mac App Store or https://developer.apple.com/download/all/ and run this script again."
    fi
  fi

  local current_dev_dir=""
  current_dev_dir="$(xcode-select -p 2>/dev/null || true)"

  if [[ "$current_dev_dir" != "$xcode_dev" ]]; then
    log "Switching active developer directory to $xcode_dev"
    sudo xcode-select --switch "$xcode_dev"
  fi

  if ! xcodebuild -license check >/dev/null 2>&1; then
    log "Accepting Xcode license agreement"
    sudo xcodebuild -license accept
  fi

  if ! xcrun --sdk macosx --show-sdk-platform-path >/dev/null 2>&1; then
    die "Xcode is installed at $xcode_app, but xcrun cannot resolve the macOS platform path."
  fi
}

ensure_homebrew() {
  load_common_paths
  if have brew; then
    return
  fi

  [[ "$AUTO_INSTALL_DEPS" == "1" ]] || die "Homebrew is required to install missing build dependencies."

  log "Installing Homebrew"
  NONINTERACTIVE=1 /bin/bash -c "$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)"
  load_common_paths
  have brew || die "Homebrew installation completed but 'brew' is still unavailable."
}

ensure_brew_package() {
  local command_name="$1"
  local formula="$2"

  if have "$command_name"; then
    return
  fi

  ensure_homebrew
  log "Installing $formula with Homebrew"
  brew install "$formula"
  load_common_paths
  have "$command_name" || die "Installed $formula, but '$command_name' is still unavailable."
}

ensure_rust() {
  load_common_paths
  if have cargo && have rustc; then
    return
  fi

  [[ "$AUTO_INSTALL_DEPS" == "1" ]] || die "Rust is required. Install it from https://rustup.rs/"

  log "Installing Rust toolchain with rustup"
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs     | sh -s -- -y --profile minimal
  load_common_paths

  have cargo || die "Rust installation completed but 'cargo' is still unavailable."
  have rustc || die "Rust installation completed but 'rustc' is still unavailable."
}

ensure_build_dependencies() {
  ensure_xcode

  have curl || die "The macOS curl command is required."

  ensure_brew_package node node
  have npm || die "Node.js is installed but npm is unavailable."
  ensure_brew_package go go
  ensure_rust

  for command in codesign security xattr ditto osascript find sed; do
    have "$command" || die "Missing required macOS system command: $command"
  done

  log "Build dependencies are ready"
  printf 'Node:  %s\n' "$(node --version)"
  printf 'npm:   %s\n' "$(npm --version)"
  printf 'Go:    %s\n' "$(go version)"
  printf 'Rust:  %s\n' "$(rustc --version)"
  printf 'Cargo: %s\n' "$(cargo --version)"
}

# A clean Apple Silicon release build used about 3.4 GiB at peak,
# including the Go cache. Leave roughly 1 GiB of headroom for bundling
# and differences in local caches.
MIN_BUILD_SPACE_MIB=4608

available_build_space_kib() {
  local available=""
  if ! available="$(df -Pk "$REPO_ROOT" | awk 'NR == 2 {print $4}')"; then
    printf 'Error: Unable to check available build space.\n' >&2
    return 1
  fi
  if [[ ! "$available" =~ ^[0-9]+$ ]]; then
    printf 'Error: Invalid available disk space reported by df: %s\n' "$available" >&2
    return 1
  fi
  printf '%s\n' "$available"
}

usage() {
  cat <<'EOF'
Usage: ./scripts/build-install-macos.sh [OPTIONS]

Options:
  --clean     Clean Cargo build artifacts (target/) without building or installing
  -h, --help  Show this help message and exit
EOF
}

cleanup_build_artifacts() {
  local reason="${1:-Less than $MIN_BUILD_SPACE_MIB MiB available; removing Cargo debug, incremental, and release artifacts}"
  log "$reason"
  # Clean generated output only. Installed applications and source files remain intact.
  cargo clean --target-dir "$REPO_ROOT/target"
}

run_clean_only() {
  local available_kib=""
  if available_kib="$(available_build_space_kib)"; then
    log "Available space before cleanup: $((available_kib / 1024)) MiB"
  fi

  if have cargo; then
    cleanup_build_artifacts "Removing Cargo debug, incremental, and release artifacts"
  elif [[ -d "$REPO_ROOT/target" ]]; then
    log "cargo not found; removing $REPO_ROOT/target directly"
    rm -rf "$REPO_ROOT/target"
  else
    log "Nothing to clean: $REPO_ROOT/target does not exist"
  fi

  if available_kib="$(available_build_space_kib)"; then
    log "Available space after cleanup: $((available_kib / 1024)) MiB"
  fi
}

ensure_build_space() {
  local minimum_kib=$((MIN_BUILD_SPACE_MIB * 1024))
  local available_kib=""
  available_kib="$(available_build_space_kib)" || exit 1
  log "Available build space: $((available_kib / 1024)) MiB (minimum: $MIN_BUILD_SPACE_MIB MiB)"

  if (( available_kib < minimum_kib )); then
    cleanup_build_artifacts
    available_kib="$(available_build_space_kib)" || exit 1
    log "Available space after cleanup: $((available_kib / 1024)) MiB"
    (( available_kib >= minimum_kib )) || die "Less than $MIN_BUILD_SPACE_MIB MiB remains after cleanup. Free additional disk space before building."
  fi
}

cleanup_space_after_install() {
  local minimum_kib=$((MIN_BUILD_SPACE_MIB * 1024))
  local available_kib=""
  if ! available_kib="$(available_build_space_kib)"; then
    log "Warning: skipping post-install disk space check."
    return 0
  fi
  log "Available space after installation: $((available_kib / 1024)) MiB (minimum: $MIN_BUILD_SPACE_MIB MiB)"

  if (( available_kib < minimum_kib )); then
    if ! cleanup_build_artifacts; then
      log "Warning: failed to clean Cargo artifacts after installation."
      return 0
    fi
    if available_kib="$(available_build_space_kib)"; then
      log "Available space after cleanup: $((available_kib / 1024)) MiB"
      if (( available_kib < minimum_kib )); then
        log "Warning: less than $MIN_BUILD_SPACE_MIB MiB remains after cleanup. Free additional disk space before the next build and installation."
      fi
    else
      log "Warning: unable to re-check available disk space after cleanup."
    fi
  fi
}

detect_signing_identity() {
  if [[ -n "$SIGN_IDENTITY" ]]; then
    printf '%s\n' "$SIGN_IDENTITY"
    return
  fi

  local identities kind matches labels count
  identities="$(security find-identity -v -p codesigning)" || die 'Unable to list valid code-signing identities.'
  for kind in 'Developer ID Application' 'Apple Development'; do
    matches="$(printf '%s\n' "$identities" | awk -F '"' -v kind="$kind: " 'index($2, kind) == 1 {print}')"
    [[ -n "$matches" ]] || continue
    labels="$(printf '%s\n' "$matches" | cut -d '"' -f 2 | LC_ALL=C sort -u)"
    count="$(printf '%s\n' "$labels" | awk 'END {print NR}')"
    if [[ "$count" -ne 1 ]]; then
      printf 'Multiple %s signing identities are available:\n%s\n' "$kind" "$labels" >&2
      die 'Set SIGN_IDENTITY to the certificate fingerprint for this build.'
    fi
    # Renewed certificates may share a display name. codesign needs an exact
    # fingerprint in that case to select a certificate unambiguously.
    printf '%s\n' "$matches" | awk '{print $2}' | LC_ALL=C sort | sed -n '1p'
    return
  done
  log 'No valid signing certificate found. Ad-hoc builds can require new Accessibility approval after each rebuild.' >&2
  printf '%s\n' '-'
}

CLEAN_ONLY=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --clean)
      CLEAN_ONLY=1
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      die "Unknown argument: $1 (run with --help for usage)"
      ;;
  esac
  shift
done

[[ "$(uname -s)" == "Darwin" ]] || die "This script only supports macOS."

load_common_paths
if [[ "$CLEAN_ONLY" == "1" ]]; then
  cd "$REPO_ROOT"
  run_clean_only
  exit 0
fi

ensure_build_dependencies

cd "$REPO_ROOT"
ensure_build_space

log "Installing JavaScript dependencies"
if [[ -f package-lock.json ]]; then
  npm ci
else
  npm install
fi

log "Building the macOS application"
# Build only the .app bundle for local installation. Avoid generating a DMG,
# because this script installs the app directly into /Applications.
# The upstream project also enables updater artifacts for official releases,
# which require the maintainer's Tauri updater private key. Disable them here.
npm run tauri -- build --bundles app --config '{"bundle":{"createUpdaterArtifacts":false}}'

log "Building the CLI binaries (cockpit, cockpit-cli)"
cargo build --release -p cockpit-cli

CLI_BINS=()
for bin_name in cockpit cockpit-cli; do
  bin_path="$REPO_ROOT/target/release/$bin_name"
  [[ -f "$bin_path" ]] || die "Build succeeded but $bin_name could not be found at $bin_path."
  CLI_BINS+=("$bin_path")
done

APP_BUNDLE="$(find "$REPO_ROOT/target" -type d -path "*/release/bundle/macos/$APP_NAME.app" -print 2>/dev/null | head -n 1 || true)"
if [[ -z "$APP_BUNDLE" ]]; then
  APP_BUNDLE="$(find "$REPO_ROOT/target" -type d -name "$APP_NAME.app" -print 2>/dev/null | head -n 1 || true)"
fi
[[ -n "$APP_BUNDLE" ]] || die "Build succeeded but $APP_NAME.app could not be found under $REPO_ROOT/target."

SELECTED_IDENTITY="$(detect_signing_identity)"
log "Signing $APP_BUNDLE"
if [[ "$SELECTED_IDENTITY" == "-" ]]; then
  codesign --force --deep --sign - "$APP_BUNDLE"
  for bin_path in "${CLI_BINS[@]}"; do
    codesign --force --sign - "$bin_path"
  done
else
  log "Using signing identity: $SELECTED_IDENTITY"
  codesign --force --deep --options runtime --timestamp --sign "$SELECTED_IDENTITY" "$APP_BUNDLE"
  for bin_path in "${CLI_BINS[@]}"; do
    codesign --force --options runtime --timestamp --sign "$SELECTED_IDENTITY" "$bin_path"
  done
fi

log "Verifying code signature"
codesign --verify --deep --strict --verbose=2 "$APP_BUNDLE"

if [[ "$SKIP_INSTALL" == "1" ]]; then
  log "Build complete (installation skipped)"
  printf '%s\n' "$APP_BUNDLE"
  printf '%s\n' "${CLI_BINS[@]}"
  exit 0
fi

DEST="$INSTALL_DIR/$APP_NAME.app"
log "Installing to $DEST"

osascript -e "tell application \"$APP_NAME\" to quit" >/dev/null 2>&1 || true
sleep 1

install_bundle() {
  rm -rf "$DEST"
  ditto "$APP_BUNDLE" "$DEST"
  xattr -dr com.apple.quarantine "$DEST" 2>/dev/null || true
}

if [[ -w "$INSTALL_DIR" ]] || [[ ! -e "$DEST" && -w "$(dirname "$INSTALL_DIR")" ]]; then
  install_bundle
else
  log "Administrator permission is required to write to $INSTALL_DIR"
  sudo rm -rf "$DEST"
  sudo ditto "$APP_BUNDLE" "$DEST"
  sudo xattr -dr com.apple.quarantine "$DEST" 2>/dev/null || true
fi

log "Verifying installed application"
codesign --verify --deep --strict --verbose=2 "$DEST"

resolve_cli_install_dir() {
  if [[ -n "$CLI_INSTALL_DIR" ]]; then
    printf '%s\n' "$CLI_INSTALL_DIR"
    return
  fi
  if [[ -d /opt/homebrew/bin && -w /opt/homebrew/bin ]]; then
    printf '%s\n' /opt/homebrew/bin
    return
  fi
  if [[ -d /usr/local/bin && -w /usr/local/bin ]]; then
    printf '%s\n' /usr/local/bin
    return
  fi
  if [[ ":$PATH:" == *":$HOME/.local/bin:"* ]]; then
    printf '%s\n' "$HOME/.local/bin"
    return
  fi
  printf '%s\n' /usr/local/bin
}

RESOLVED_CLI_DIR="$(resolve_cli_install_dir)"
log "Installing CLI binaries to $RESOLVED_CLI_DIR"

install_cli_bins() {
  local use_sudo="${1:-0}"
  if [[ "$use_sudo" == "1" ]]; then
    sudo mkdir -p "$RESOLVED_CLI_DIR"
  else
    mkdir -p "$RESOLVED_CLI_DIR"
  fi
  for bin_path in "${CLI_BINS[@]}"; do
    local bin_name dest_bin
    bin_name="$(basename "$bin_path")"
    dest_bin="$RESOLVED_CLI_DIR/$bin_name"
    if [[ "$use_sudo" == "1" ]]; then
      sudo install -m 0755 "$bin_path" "$dest_bin"
      sudo xattr -d com.apple.quarantine "$dest_bin" 2>/dev/null || true
    else
      install -m 0755 "$bin_path" "$dest_bin"
      xattr -d com.apple.quarantine "$dest_bin" 2>/dev/null || true
    fi
    codesign --verify --strict "$dest_bin"
  done
}

if [[ -w "$RESOLVED_CLI_DIR" ]] || [[ ! -e "$RESOLVED_CLI_DIR" && -w "$(dirname "$RESOLVED_CLI_DIR")" ]]; then
  install_cli_bins 0
else
  log "Administrator permission is required to write to $RESOLVED_CLI_DIR"
  install_cli_bins 1
fi

printf '\nInstalled successfully: %s\n' "$DEST"
printf 'CLI binaries installed: %s/cockpit, %s/cockpit-cli\n' "$RESOLVED_CLI_DIR" "$RESOLVED_CLI_DIR"
if [[ ":$PATH:" != *":$RESOLVED_CLI_DIR:"* ]]; then
  printf 'Note: %s is not currently in your PATH.\n' "$RESOLVED_CLI_DIR"
fi
printf 'Signing identity: %s\n' "$SELECTED_IDENTITY"
if [[ "$SELECTED_IDENTITY" == "-" ]]; then
  printf 'This is an ad-hoc signed local build intended for installation on your own Mac(s).\n'
  printf 'It does not use TestFlight and has no TestFlight expiration.\n'
else
  printf 'Certificate signing was used. This script does not notarize the app.\n'
fi

cleanup_space_after_install

if [[ "$LAUNCH_APP" == "1" ]]; then
  log "Launching application: $DEST"
  open "$DEST"
fi
