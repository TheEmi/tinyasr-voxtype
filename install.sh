#!/usr/bin/env bash
# Build tinyasr-whisper-cli, download a tinyasr model, and point Voxtype at it.
#
#   ./install.sh                 English (en-ru-uk model), configure Voxtype, restart it
#   ./install.sh --lang ro       another language (picks the model whose name lists it)
#   ./install.sh --no-configure  build and download only; leave Voxtype's config alone
#   ./install.sh --portable      build without -C target-cpu=native (to copy the binary elsewhere)
#
# Environment: PREFIX (default ~/.local; the binary goes to $PREFIX/bin),
#              TINYASR_MODELS_DIR (default ~/.local/share/tinyasr/models).
set -euo pipefail
cd "$(dirname "$0")"

# Hugging Face revision the checksums in models.sha256 were taken from.
HF_REV=0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239
HF_BASE="https://huggingface.co/TelegramMessenger/TinyASR/resolve/$HF_REV/models"

lang=en configure=1 portable=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --lang) lang="${2:?--lang needs a code, e.g. en}"; shift ;;
    --no-configure) configure=0 ;;
    --portable) portable=1 ;;
    -h|--help) sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $1 (see --help)" >&2; exit 2 ;;
  esac
  shift
done
lang="${lang,,}"
prefix="${PREFIX:-$HOME/.local}"
models_dir="${TINYASR_MODELS_DIR:-$HOME/.local/share/tinyasr/models}"
bin="$prefix/bin/tinyasr-whisper-cli"

say() { printf '\033[1m==> %s\033[0m\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }
for tool in cargo curl gunzip sha256sum; do
  command -v "$tool" >/dev/null || die "$tool is required (cargo: install Rust, e.g. 'pacman -S rust' or rustup)"
done

# Model file for the language: en-ru-uk for English, else the first model whose name lists it.
model=""
if [[ $lang == en || $lang == ru || $lang == uk ]]; then
  model=en-ru-uk.tzf
else
  while read -r _ name; do
    stem="${name%.tzf.gz}"
    [[ "$name" == *.tzf.gz && "-$stem-" == *"-$lang-"* ]] && { model="$stem.tzf"; break; }
  done < models.sha256
fi
[[ -n "$model" ]] || die "no tinyasr model for language '$lang'; models: $(grep -o '[a-z-]*\.tzf\.gz' models.sha256 | sed 's/\.tzf\.gz//' | tr '\n' ' ')"

fetch() { # fetch <file>: download <file>.gz, check its sha256, unpack into models_dir
  local f="$1" want tmp
  if [[ -s "$models_dir/$f" ]]; then echo "    $f already present"; return; fi
  want="$(awk -v n="$f.gz" '$2 == n { print $1 }' models.sha256)"
  [[ -n "$want" ]] || die "$f.gz is not in models.sha256"
  tmp="$(mktemp "$models_dir/.$f.XXXXXX")"
  echo "    downloading $f.gz"
  curl -fL --progress-bar -o "$tmp" "$HF_BASE/$f.gz" || { rm -f "$tmp"; die "download of $f.gz failed"; }
  if [[ "$(sha256sum "$tmp" | cut -d' ' -f1)" != "$want" ]]; then rm -f "$tmp"; die "checksum mismatch for $f.gz"; fi
  gunzip -c "$tmp" > "$tmp.out" && mv "$tmp.out" "$models_dir/$f"
  rm -f "$tmp"
}

say "Building tinyasr-whisper-cli"
if [[ $portable == 1 ]]; then cargo build --release --locked
else RUSTFLAGS="${RUSTFLAGS:-} -C target-cpu=native" cargo build --release --locked; fi
install -Dm755 target/release/tinyasr-whisper-cli "$bin"
echo "    installed $bin"

say "Downloading the model for '$lang' ($model) into $models_dir"
mkdir -p "$models_dir"
fetch "$model"
fetch silero_vad.onnx

if [[ $configure == 0 ]]; then
  say "Done. Voxtype not configured (--no-configure); see README.md for the settings."
  exit 0
fi
command -v voxtype >/dev/null || die "voxtype not found; installed the binary and model only. Re-run once Voxtype is installed."

config="${XDG_CONFIG_HOME:-$HOME/.config}/voxtype/config.toml"
if [[ -f "$config" ]]; then
  backup="$config.bak-$(date +%Y%m%d-%H%M%S)"
  cp "$config" "$backup"
  say "Configuring Voxtype (backup of your config: $backup)"
else
  say "Configuring Voxtype"
fi
# Path first, then mode: Voxtype warns about cli mode while no whisper-cli is configured.
voxtype config set whisper.whisper_cli_path "$bin" >/dev/null
voxtype config set whisper.model "$models_dir/$model" >/dev/null
voxtype config set whisper.language "$lang" >/dev/null
voxtype config set whisper.mode cli >/dev/null
voxtype config set engine whisper >/dev/null
voxtype config validate-selection

if systemctl --user is-active --quiet voxtype 2>/dev/null; then
  systemctl --user restart voxtype && echo "    restarted the voxtype service"
else
  echo "    voxtype is not running as a systemd user service; restart it yourself to apply the config"
fi
say "Done. Dictate as usual; transcription now runs on tinyasr ($model)."
