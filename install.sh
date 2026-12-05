#!/bin/sh
# Install foremAIn's binaries (foremain and abusd) from a GitHub release.
#
#   curl -fsSL https://raw.githubusercontent.com/dfarrel1/foremain/main/install.sh | sh
#
# Or run `foremain audit` without installing anything (design 35.10): the
# binary is downloaded into a temporary directory, checked the same way, run
# with the arguments after --audit, and the directory is removed.
#
#   curl -fsSL https://raw.githubusercontent.com/dfarrel1/foremain/main/install.sh | sh -s -- --audit
#
# What it does (design 18.2):
#   - downloads the release archives for this computer and SHA256SUMS;
#   - checks each archive's SHA-256 against SHA256SUMS, and stops if it does
#     not match or if neither sha256sum nor shasum is installed;
#   - when the GitHub CLI (gh) is installed and logged in, checks each archive's build
#     attestation with `gh attestation verify`, and stops if that fails;
#   - copies foremain and abusd into ~/.local/bin.
# It never uses sudo, never edits shell startup files and installs no harness
# adapter: it prints the PATH line and the `foremain adapter install` command
# for each harness it finds, for you to run.
#
# Environment:
#   FOREMAIN_VERSION         release tag to install, e.g. v0.1.0 (default: the latest release)
#   FOREMAIN_BASE_URL        URL of the directory holding the archives and SHA256SUMS,
#                            for a mirror or a local copy (http://, https:// or file://);
#                            default: the GitHub release for FOREMAIN_VERSION
#   FOREMAIN_NO_ATTESTATION  set to 1 to skip `gh attestation verify` even when gh is installed
#                            (for a mirror of a release that has no attestations)

set -eu

REPO="dfarrel1/foremain"
BINS="foremain abusd"
DEST="${HOME:?HOME is not set}/.local/bin"

mode=install
if [ "${1:-}" = "--audit" ]; then
  mode=audit
  shift
  BINS="foremain"
fi

# In audit mode the receipt owns standard output (it may be --json).
say() { if [ "$mode" = audit ]; then printf 'install.sh: %s\n' "$*" >&2; else printf 'install.sh: %s\n' "$*"; fi; }
die() { printf 'install.sh: error: %s\n' "$*" >&2; exit 1; }

case "$(uname -s)" in
  Darwin) os=apple-darwin ;;
  Linux) os=unknown-linux-musl ;;
  *) die "no release archive for $(uname -s); build from source: cargo install --path crates/foremain --locked" ;;
esac
case "$(uname -m)" in
  arm64 | aarch64) arch=aarch64 ;;
  x86_64 | amd64) arch=x86_64 ;;
  *) die "no release archive for $(uname -m); build from source: cargo install --path crates/foremain --locked" ;;
esac
target="$arch-$os"

version="${FOREMAIN_VERSION:-latest}"
if [ -n "${FOREMAIN_BASE_URL:-}" ]; then
  base="${FOREMAIN_BASE_URL%/}"
elif [ "$version" = latest ]; then
  base="https://github.com/$REPO/releases/latest/download"
else
  base="https://github.com/$REPO/releases/download/$version"
fi

if command -v curl >/dev/null 2>&1; then
  fetch() { curl --proto '=https,file,http' -fsSL -o "$2" "$1"; }
elif command -v wget >/dev/null 2>&1; then
  fetch() { wget -q -O "$2" "$1"; }
else
  die "needs curl or wget to download"
fi

if command -v sha256sum >/dev/null 2>&1; then
  sha256() { sha256sum "$1" | cut -d ' ' -f 1; }
elif command -v shasum >/dev/null 2>&1; then
  sha256() { shasum -a 256 "$1" | cut -d ' ' -f 1; }
else
  die "needs sha256sum or shasum to check the download; install one and run again"
fi

tmp="$(mktemp -d 2>/dev/null || mktemp -d -t foremain)"
trap 'rm -rf "$tmp"' EXIT INT TERM

if [ "$mode" = audit ]; then
  say "downloading foremAIn ($version, $target) from $base to run it once"
else
  say "installing foremAIn ($version, $target) from $base"
fi
fetch "$base/SHA256SUMS" "$tmp/SHA256SUMS" || die "could not download $base/SHA256SUMS"

attest=yes
if [ "${FOREMAIN_NO_ATTESTATION:-}" = 1 ]; then
  attest=no
  say "skipping attestation check: FOREMAIN_NO_ATTESTATION=1"
elif ! command -v gh >/dev/null 2>&1; then
  attest=no
  say "skipping attestation check: gh (GitHub CLI) is not installed; the SHA-256 check still runs"
elif ! gh auth status >/dev/null 2>&1; then
  attest=no
  say "skipping attestation check: gh is not logged in (gh auth login turns it on); the SHA-256 check still runs"
fi

for bin in $BINS; do
  archive="$bin-$target.tar.gz"
  fetch "$base/$archive" "$tmp/$archive" || die "could not download $base/$archive"

  want="$(awk -v f="$archive" '{ n = $2; sub(/^\*/, "", n); if (n == f) { print $1; exit } }' "$tmp/SHA256SUMS")"
  [ -n "$want" ] || die "$archive is not listed in SHA256SUMS"
  got="$(sha256 "$tmp/$archive")"
  [ "$got" = "$want" ] || die "$archive: SHA-256 is $got, SHA256SUMS says $want; not installing"
  say "$archive: SHA-256 matches SHA256SUMS"

  if [ "$attest" = yes ]; then
    gh attestation verify "$tmp/$archive" --repo "$REPO" \
      --signer-workflow "$REPO/.github/workflows/release.yml" >/dev/null ||
      die "$archive: gh attestation verify failed; not installing (set FOREMAIN_NO_ATTESTATION=1 to skip this check)"
    say "$archive: attestation verified"
  fi

  mkdir -p "$tmp/x-$bin"
  tar -xzf "$tmp/$archive" -C "$tmp/x-$bin"
  found="$(find "$tmp/x-$bin" -type f -name "$bin" | head -n 1)"
  [ -n "$found" ] || die "$archive holds no $bin binary"
  mv "$found" "$tmp/$bin.bin"
done

# foremain.wasm travels in the foremain archive (checked by its SHA-256 above)
# and goes beside the binary, where `foremain serve` and the lens load it.
wasm="$(find "$tmp/x-foremain" -type f -name foremain.wasm 2>/dev/null | head -n 1)"
case " $BINS " in
  *" foremain "*) [ -n "$wasm" ] || die "foremain-$target.tar.gz holds no foremain.wasm" ;;
esac

if [ "$mode" = audit ]; then
  chmod 755 "$tmp/foremain.bin"
  say "running foremain audit from $tmp (removed when it finishes; nothing is installed)"
  status=0
  "$tmp/foremain.bin" audit "$@" || status=$?
  exit "$status"
fi

mkdir -p "$DEST"
for bin in $BINS; do
  # Copy beside the destination, then rename: a running foremain is not
  # overwritten in place.
  cp "$tmp/$bin.bin" "$DEST/.$bin.new"
  chmod 755 "$DEST/.$bin.new"
  mv -f "$DEST/.$bin.new" "$DEST/$bin"
  say "installed $DEST/$bin"
done
if [ -n "$wasm" ]; then
  cp "$wasm" "$DEST/.foremain.wasm.new"
  chmod 644 "$DEST/.foremain.wasm.new"
  mv -f "$DEST/.foremain.wasm.new" "$DEST/foremain.wasm"
  say "installed $DEST/foremain.wasm"
fi

case ":${PATH:-}:" in
  *":$DEST:"*) ;;
  *)
    say "$DEST is not on your PATH. Add this line to your shell's startup file:"
    # shellcheck disable=SC2016 # printed for the reader to paste, unexpanded
    printf '\n  export PATH="$HOME/.local/bin:$PATH"\n\n'
    ;;
esac

found_harness=no
for pair in claude:claude-code codex:codex gemini:gemini agy:antigravity pi:pi hermes:hermes; do
  prog="${pair%%:*}"
  harness="${pair#*:}"
  if command -v "$prog" >/dev/null 2>&1; then
    if [ "$found_harness" = no ]; then
      say "harnesses found on PATH; wire foremAIn into each with (dry run first, then --apply):"
      found_harness=yes
    fi
    printf '  foremain adapter install %s\n' "$harness"
  fi
done
if [ "$found_harness" = no ]; then
  say "no harness found on PATH (claude, codex, gemini, agy, pi, hermes); see: foremain adapter install --help"
fi
