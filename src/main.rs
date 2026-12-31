//! A stand-in for whisper.cpp's `whisper-cli`, backed by tinyasr.
//!
//! voxtype (`[whisper] mode = "cli"`) runs:
//!   <bin> --model <ggml.bin> --file <in.wav> --output-json --output-file <base>
//!         --threads N --no-prints --language en
//! and reads `<base>.json` ({"transcription":[{"text": ...}]}).
//!
//! `--model` is ignored unless it points at a `.tzf` file: the tinyasr model comes from
//! $TINYASR_MODEL, else the model in $TINYASR_MODELS_DIR (default ~/.local/share/tinyasr/models)
//! whose file name lists the --language (en-ru-uk.tzf for English); the VAD from
//! $TINYASR_VAD (default: silero_vad.onnx next to the model).

use std::path::PathBuf;
use std::process::ExitCode;

struct Args {
    model: Option<PathBuf>,
    file: Option<PathBuf>,
    output_file: Option<PathBuf>,
    output_json: bool,
    threads: usize,
    language: String,
    quiet: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args { model: None, file: None, output_file: None, output_json: false, threads: 4, language: "en".into(), quiet: false };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut val = |name: &str| it.next().ok_or_else(|| format!("{name} needs a value"));
        match arg.as_str() {
            "-m" | "--model" => a.model = Some(val(&arg)?.into()),
            "-f" | "--file" => a.file = Some(val(&arg)?.into()),
            "-of" | "--output-file" => a.output_file = Some(val(&arg)?.into()),
            "-oj" | "--output-json" => a.output_json = true,
            "-t" | "--threads" => a.threads = val(&arg)?.parse().map_err(|_| "bad --threads")?,
            "-l" | "--language" => a.language = val(&arg)?,
            "-np" | "--no-prints" => a.quiet = true,
            // Flags with a value that we accept and ignore.
            "-bs" | "--beam-size" | "-bo" | "--best-of" | "--prompt" | "-p" | "--processors" => {
                val(&arg)?;
            }
            // Anything else (e.g. -nt, -tr, --no-gpu) is ignored.
            _ => {}
        }
    }
    Ok(a)
}

/// Reads a RIFF WAVE file as mono f32 samples at its own rate (PCM 16-bit or IEEE float 32-bit).
fn read_wav(path: &std::path::Path) -> Result<(Vec<f32>, u32), String> {
    let b = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return Err("not a WAV file".into());
    }
    let u16_at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    let u32_at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    let (mut fmt, mut channels, mut rate, mut bits) = (0u16, 0u16, 0u32, 0u16);
    let mut i = 12;
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let len = u32_at(i + 4) as usize;
        let body = i + 8;
        let end = (body + len).min(b.len());
        if id == b"fmt " && len >= 16 {
            fmt = u16_at(body);
            channels = u16_at(body + 2);
            rate = u32_at(body + 4);
            bits = u16_at(body + 14);
            if fmt == 0xFFFE && len >= 26 {
                fmt = u16_at(body + 24); // WAVE_FORMAT_EXTENSIBLE: sub-format GUID starts with the tag
            }
        } else if id == b"data" {
            let data = &b[body..end];
            let ch = channels.max(1) as usize;
            let frame: Vec<f32> = match (fmt, bits) {
                (1, 16) => data.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect(),
                (3, 32) => data.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect(),
                _ => return Err(format!("unsupported WAV encoding (format {fmt}, {bits} bits)")),
            };
            let mono = if ch == 1 { frame } else { frame.chunks_exact(ch).map(|f| f.iter().sum::<f32>() / ch as f32).collect() };
            return Ok((mono, rate));
        }
        i = body + len + (len & 1);
    }
    Err("WAV has no data chunk".into())
}

/// Linear resampling to 16 kHz (voxtype already records at 16 kHz; this is a fallback).
fn to_16k(x: Vec<f32>, rate: u32) -> Vec<f32> {
    if rate == 16000 || x.is_empty() {
        return x;
    }
    let ratio = rate as f64 / 16000.0;
    let n = (x.len() as f64 / ratio) as usize;
    (0..n)
        .map(|k| {
            let p = k as f64 * ratio;
            let i = p as usize;
            let t = (p - i as f64) as f32;
            let a = x[i];
            let b = *x.get(i + 1).unwrap_or(&a);
            a + (b - a) * t
        })
        .collect()
}

fn json_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o
}

fn ts(s: f32) -> String {
    let ms = (s.max(0.0) * 1000.0).round() as u64;
    format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

/// The model in `dir` for `lang`: files are named by their languages (en-ru-uk.tzf, ro-sq.tzf, ...).
/// en-ru-uk.tzf is the default, and the choice when several models have the language.
fn model_for(dir: &std::path::Path, lang: &str) -> PathBuf {
    const DEFAULT: &str = "en-ru-uk";
    let base = lang.split(['-', '_']).next().unwrap_or("").to_ascii_lowercase();
    let has = |stem: &str| stem.split('-').any(|l| l == base);
    if base.is_empty() || base == "auto" || has(DEFAULT) {
        return dir.join(format!("{DEFAULT}.tzf"));
    }
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "tzf") && p.file_stem().and_then(|s| s.to_str()).is_some_and(has))
        .collect();
    found.sort();
    found.into_iter().next().unwrap_or_else(|| dir.join(format!("{DEFAULT}.tzf")))
}

fn run() -> Result<(), String> {
    let a = parse_args()?;
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let dir = std::env::var_os("TINYASR_MODELS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share/tinyasr/models"));
    let model = match (std::env::var_os("TINYASR_MODEL"), &a.model) {
        (Some(p), _) => PathBuf::from(p),
        (None, Some(m)) if m.extension().is_some_and(|e| e == "tzf") => m.clone(),
        _ => model_for(&dir, &a.language),
    };
    let vad = std::env::var_os("TINYASR_VAD")
        .map(PathBuf::from)
        .unwrap_or_else(|| model.with_file_name("silero_vad.onnx"));

    let mut models = tinyasr::Models::load_file(&model, &vad)
        .map_err(|e| format!("loading {} / {}: {e}", model.display(), vad.display()))?;
    models.set_threads(a.threads.max(1));

    let lang = match a.language.as_str() {
        "" | "auto" => models.langs().first().map(|s| s.to_string()).unwrap_or_else(|| "en".into()),
        l => l.to_string(),
    };
    let mut tr = tinyasr::Transcription::new(&models, &lang, tinyasr::DEFAULT_BEAM)?;
    let file = a.file.ok_or("--file is required")?;
    let (pcm, rate) = read_wav(&file)?;
    let pcm = to_16k(pcm, rate);
    tr.push(&pcm);
    tr.finish();

    // One whisper-style segment per decoded piece.
    let mut segments: Vec<(f32, f32, String)> = Vec::new();
    for words in tr.by_ref() {
        let mut text = String::new();
        for w in &words {
            if !w.join {
                text.push(' ');
            }
            text.push_str(&w.text);
        }
        if let (Some(f), Some(l)) = (words.first(), words.last()) {
            segments.push((f.start, l.end, text));
        }
    }

    let full: String = segments.iter().map(|s| s.2.as_str()).collect::<String>();
    if a.output_json {
        let base = a.output_file.ok_or("--output-json needs --output-file")?;
        let mut j = String::from("{\"systeminfo\":\"tinyasr\",\"model\":{\"type\":\"tinyasr\"},\"result\":{\"language\":\"");
        j.push_str(&json_escape(&lang));
        j.push_str("\"},\"transcription\":[");
        for (k, (s, e, t)) in segments.iter().enumerate() {
            if k > 0 {
                j.push(',');
            }
            j.push_str(&format!(
                "{{\"timestamps\":{{\"from\":\"{}\",\"to\":\"{}\"}},\"offsets\":{{\"from\":{},\"to\":{}}},\"text\":\"{}\"}}",
                ts(*s), ts(*e), (s * 1000.0) as u64, (e * 1000.0) as u64, json_escape(t)
            ));
        }
        j.push_str("]}\n");
        let mut out = base.into_os_string();
        out.push(".json");
        std::fs::write(&out, j).map_err(|e| format!("writing {}: {e}", PathBuf::from(&out).display()))?;
    }
    if !a.quiet || !a.output_json {
        println!("{}", full.trim());
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("tinyasr-whisper-cli: {e}");
            ExitCode::FAILURE
        }
    }
}
