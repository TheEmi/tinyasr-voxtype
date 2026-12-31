# tinyasr-voxtype

Use [tinyasr](https://github.com/dkaraush/tinyasr), Telegram's small on-device speech
recognizer, as the transcription engine of [Voxtype](https://github.com/peteonrails/voxtype)
push-to-talk dictation on Linux.

`tinyasr-whisper-cli` behaves like whisper.cpp's `whisper-cli` as far as Voxtype is concerned,
so Voxtype runs it through its existing `[whisper] mode = "cli"` setting. No Voxtype patch needed.

Why: on an 11-second clip (Ryzen 7 5800H, CPU only), Voxtype took **0.34 s** with tinyasr
against **1.1 s** with Whisper `base.en`, using about a sixth of the CPU time. Per tinyasr's own
benchmark, its English model (7.8% WER on FLEURS) is more accurate than Whisper base (11.7%),
at 38 MB instead of 148 MB. It covers 75 languages in ~30–40 MB models.

## Install

Needs Voxtype (tested with 1.3.2), Rust (`cargo`), `curl`, `gunzip` and `sha256sum`.

```sh
git clone https://github.com/TheEmi/tinyasr-voxtype.git
cd tinyasr-voxtype
./install.sh            # English; or e.g. ./install.sh --lang ro
```

The installer:

1. builds `tinyasr-whisper-cli` and installs it to `~/.local/bin` (set `PREFIX` to change);
2. downloads the model for your language and the Silero VAD model from
   [Hugging Face](https://huggingface.co/TelegramMessenger/TinyASR), at a pinned revision,
   checks them against `models.sha256`, and unpacks them into `~/.local/share/tinyasr/models`;
3. backs up `~/.config/voxtype/config.toml` (`config.toml.bak-<date>`), sets Voxtype to use
   it (below), checks the selection, and restarts the `voxtype` user service.

`--no-configure` skips step 3. `--portable` builds without `-C target-cpu=native` (for a
binary you copy to other machines). Re-run the installer to update; models already present
are kept.

## What changes in your Voxtype config

The installer only uses `voxtype config set`, which keeps your comments and other settings:

```toml
engine = "whisper"

[whisper]
mode = "cli"                                            # was "local"
whisper_cli_path = "/home/you/.local/bin/tinyasr-whisper-cli"
model = "/home/you/.local/share/tinyasr/models/en-ru-uk.tzf"   # was e.g. "base.en"
language = "en"
```

To set it up by hand instead: build with `cargo build --release`, put the binary and the
unpacked models where you like, run the same `voxtype config set` commands, then
`systemctl --user restart voxtype`.

Two things to know:

- `whisper.model` must point to a file that exists: Voxtype refuses to start otherwise. Pointing
  it at the `.tzf` model is what lets you delete the old Whisper `.bin` model.
- After a Voxtype update, run `voxtype config validate-selection` (or `voxtype doctor`). If an
  update ever changes how `cli` mode calls `whisper-cli`, `tinyasr-whisper-cli` is the part
  to fix; the contract it implements is described below.

## Languages

tinyasr recognizes one language per model and has no automatic detection here, so set the
language you dictate in: `./install.sh --lang de` picks `fr-de.tzf`, `--lang ro` picks
`ro-sq.tzf`, and so on. English uses `en-ru-uk.tzf`. With `language = "auto"`, the model's
first language is used. The model files and the languages they cover are listed in
`models.sha256` and in tinyasr's [benchmark](https://dkaraush.github.io/tinyasr/benchmark.html).

## Going back to Whisper

```sh
voxtype setup --download --model base.en        # if you deleted it
voxtype config set whisper.model base.en
voxtype config set whisper.mode local
systemctl --user restart voxtype
```

Or restore the backup the installer made. Then remove `~/.local/bin/tinyasr-whisper-cli` and
`~/.local/share/tinyasr` if you like.

## How it works

In `cli` mode Voxtype runs, for each dictation:

```
tinyasr-whisper-cli --model <whisper.model> --file <recording.wav> --output-json \
    --output-file <base> --threads N --no-prints --language <whisper.language>
```

and reads `<base>.json`, whisper.cpp's JSON shape (`{"transcription":[{"text": ...}]}`).
`tinyasr-whisper-cli` reads the WAV (16-bit PCM or 32-bit float, any channel count; resampled
to 16 kHz if needed), runs tinyasr's full-context pass, and writes one segment per decoded
piece. Without `--output-json` it prints the text, so you can also try it directly:

```sh
tinyasr-whisper-cli --file recording.wav --language en
```

Model lookup: `--model` when it ends in `.tzf`; else `$TINYASR_MODEL`; else the model in
`$TINYASR_MODELS_DIR` (default `~/.local/share/tinyasr/models`) whose name lists the language.
The VAD is `$TINYASR_VAD`, or `silero_vad.onnx` next to the model.

## Troubleshooting

- `journalctl --user -u voxtype -f` shows what Voxtype runs and any error from the tool.
- `tinyasr-whisper-cli --file x.wav --language xx` prints the languages the model has.
- Run the tool by hand on a WAV (`pw-record --rate 16000 --channels 1 test.wav`) to check it.

## License and credits

The code in this repository is Apache-2.0 (see `LICENSE`). `vendor/tinyasr` is tinyasr's source,
unchanged, at the commit named in `vendor/tinyasr/UPSTREAM` (Apache-2.0, see its `LICENSE`); the
crates.io release of tinyasr is older and doesn't load the current models. The models are
tinyasr's (Apache-2.0); voice activity detection uses [Silero VAD](https://github.com/snakers4/silero-vad) (MIT).
This project is not affiliated with Telegram or Voxtype.
