#!/usr/bin/env bash
# Install sonic-cli and its sidecars for the current user.
set -euo pipefail

REPO="${SONIC_REPO:-TheeHk-blip/sonic-ripper}"
VERSION="${SONIC_VERSION:-v1.0.9}"
SIDECAR_TAG="${SONIC_SIDECAR_TAG:-sidecar-binaries-v1}"
TOOLS_DIR="${SONIC_TOOLS_DIR:-$HOME/.sonic-cli}"
BIN_DIR="${SONIC_BIN_DIR:-$HOME/.local/bin}"

log() { printf '\033[1;33m==>\033[0m %s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

command -v curl >/dev/null 2>&1 || die 'curl is required (install curl and retry)'

detect_target() {
  local os arch
  os="$(uname -s)"
  arch="$(uname -m)"
  case "$os" in
    Linux)
      case "$arch" in
        x86_64 | amd64) printf 'x86_64-unknown-linux-gnu' ;;
        aarch64 | arm64) printf 'aarch64-unknown-linux-gnu' ;;
        *) die "unsupported Linux architecture: $arch" ;;
      esac
      ;;
    Darwin)
      case "$arch" in
        x86_64) printf 'x86_64-apple-darwin' ;;
        arm64) printf 'aarch64-apple-darwin' ;;
        *) die "unsupported macOS architecture: $arch" ;;
      esac
      ;;
    *) die "unsupported OS: $os (use install-cli.ps1 on Windows)" ;;
  esac
}

TARGET="$(detect_target)"

download() {
  local url="$1" dest="$2" tmp
  tmp="$(mktemp "${dest}.XXXXXX")"
  if ! curl -fsSL --retry 3 --proto '=https' --tlsv1.2 -o "$tmp" "$url"; then
    rm -f "$tmp"
    return 1
  fi
  mv "$tmp" "$dest"
}

release_url() {
  printf 'https://github.com/%s/releases/download/%s/%s' "$REPO" "$1" "$2"
}

ensure_path() {
  local line shell_name profile
  shell_name="$(basename "${SHELL:-bash}")"
  case "$shell_name" in
    fish)
      profile="$HOME/.config/fish/config.fish"
      line="fish_add_path $BIN_DIR"
      mkdir -p "$(dirname "$profile")"
      if ! grep -Fq "$line" "$profile" 2>/dev/null; then
        printf '\n%s\n' "$line" >>"$profile"
      fi
      ;;
    zsh)
      profile="$HOME/.zshrc"
      line="export PATH=\"$BIN_DIR:\$PATH\""
      touch "$profile"
      if ! grep -Fq "$BIN_DIR" "$profile"; then
        printf '\n%s\n' "$line" >>"$profile"
      fi
      ;;
    *)
      profile="$HOME/.bashrc"
      line="export PATH=\"$BIN_DIR:\$PATH\""
      touch "$profile"
      if ! grep -Fq "$BIN_DIR" "$profile"; then
        printf '\n%s\n' "$line" >>"$profile"
      fi
      ;;
  esac
  printf '%s' "$profile"
}

log "Installing Sonic CLI tools to $TOOLS_DIR"
mkdir -p "$TOOLS_DIR" "$BIN_DIR"

log "Downloading sonic-cli for $TARGET"
if ! download "$(release_url "$VERSION" "sonic-cli-$TARGET")" "$TOOLS_DIR/sonic-cli"; then
  die "no prebuilt sonic-cli asset for $TARGET in release $VERSION"
fi

for tool in sonic-yt-dlp sonic-ffmpeg sonic-deno; do
  log "Downloading $tool for $TARGET"
  download "$(release_url "$SIDECAR_TAG" "$tool-$TARGET")" "$TOOLS_DIR/$tool"
done

chmod +x "$TOOLS_DIR/sonic-cli" "$TOOLS_DIR/sonic-yt-dlp" \
  "$TOOLS_DIR/sonic-ffmpeg" "$TOOLS_DIR/sonic-deno"

cat >"$BIN_DIR/sonic-cli" <<EOF
#!/usr/bin/env sh
set -e
: "\${SONIC_TOOLS_DIR:=\$HOME/.sonic-cli}"
: "\${SONIC_BINARIES_DIR:=\$SONIC_TOOLS_DIR}"
export SONIC_TOOLS_DIR SONIC_BINARIES_DIR
exec "\$SONIC_TOOLS_DIR/sonic-cli" "\$@"
EOF

chmod +x "$BIN_DIR/sonic-cli"

PROFILE="$(ensure_path)"
export PATH="$BIN_DIR:$PATH"

log "Installed sonic-cli into $BIN_DIR"
printf '  shell profile updated: %s\n' "$PROFILE"
printf '  tools directory:       %s\n' "$TOOLS_DIR"
printf '\nOpen a new terminal, then try:\n'
printf '  sonic-cli catalog "Sade" --status-only\n'
printf '  sonic-cli --help\n'
