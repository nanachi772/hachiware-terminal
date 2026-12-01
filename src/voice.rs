//! prod60: voice input for the chat box. Everything runs on this PC: the microphone is read with waveIn (16 kHz mono PCM16),
//! the text comes from SenseVoiceSmall (int8) through sherpa-onnx, and no audio ever leaves the machine.
//! UI process only (the host and the protocol know nothing about it). The model is NOT shipped: it is fetched on first use
//! (curl.exe + tar.exe, both part of Windows) into <data>\voice\sensevoice after the user agrees, size and sha256 pinned.
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Sender};

/// Where the model comes from (the sherpa-onnx project's own release) and what it must be. A mismatch aborts the install.
pub const MODEL_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-int8-2024-07-17.tar.bz2";
/// size of the downloaded .tar.bz2 archive (163 MB, equals the GitHub release asset Content-Length); the extracted model.int8.onnx on disk is 239,233,841 bytes (239 MB) - a different number on purpose
pub const MODEL_BYTES: u64 = 163_002_883;
pub const MODEL_SHA256: &str = "7d1efa2138a65b0b488df37f8b89e3d91a60676e416f515b952358d83dfd347e";
pub const MODEL_FILES: [&str; 2] = ["model.int8.onnx", "tokens.txt"];
/// Longest recording kept (seconds). Stop-then-batch decodes ~18 ms per audio second here; 65 s took 1.8 s.
pub const MAX_SECS: usize = 90;
const NO_WINDOW: u32 = 0x0800_0000;

/// prod80: which recognizer the settings row 音声モデル picks. Each kind has its own folder, so both can sit on disk side by side.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind { Light, High }
/// High = Whisper large-v3-turbo int8 from the sherpa-onnx author's Hugging Face repo, pinned to one commit. (file, bytes, sha256 as published by HF for that LFS file)
pub const HIGH_BASE: &str = "https://huggingface.co/csukuangfj/sherpa-onnx-whisper-turbo/resolve/2ca6ff69fc878651b770880507669577ac41c2ff";
pub const HIGH_FILES: [(&str, u64, &str); 3] = [
    ("turbo-encoder.int8.onnx", 674_716_297, "b02dcdf54f348741e93fe732b67d933c8dcb6735655f710640143081db38878b"),
    ("turbo-decoder.int8.onnx", 361_080_764, "20accd02388482eb3a46bd615631adfdc85e1eb2c7db9ea3f02a40ffe6b81547"),
    ("turbo-tokens.txt", 816_730, "b34b360dbb493e781e479794586d661700670d65564001f23024971d1f2fa126"), // not an LFS file: HF publishes only its git blob id (a4edf0b7...), so this is pinned from the copy that was inspected (report-prod80.md)
];
/// Whisper works on 30 s windows; recordings are cut into pieces this long (samples at 16 kHz) at their quietest point
const WHISPER_MAX: usize = 28 * 16_000;
impl Kind {
    pub fn from_cfg(v: &str) -> Kind { if v == "high" { Kind::High } else { Kind::Light } }
    pub fn id(self) -> &'static str { match self { Kind::Light => "light", Kind::High => "high" } }
    pub fn label(self) -> &'static str { match self { Kind::Light => "軽量", Kind::High => "高精度" } }
    pub fn model_name(self) -> &'static str { match self { Kind::Light => "SenseVoice", Kind::High => "Whisper large-v3-turbo" } }
    pub fn size_label(self) -> &'static str { match self { Kind::Light => "約163MB", Kind::High => "約1.04GB" } }
    pub fn source(self) -> &'static str { match self { Kind::Light => "github.com/k2-fsa/sherpa-onnx", Kind::High => "huggingface.co/csukuangfj（sherpa-onnx 公式）" } }
    pub fn dir(self) -> PathBuf { crate::proto::data_dir().join("voice").join(match self { Kind::Light => "sensevoice", Kind::High => "whisper-turbo" }) }
    pub fn files(self) -> Vec<&'static str> { match self { Kind::Light => MODEL_FILES.to_vec(), Kind::High => HIGH_FILES.iter().map(|f| f.0).collect() } }
}
/// "Installed" = every file is there. A half-finished download lives in a temp folder and never looks installed.
pub fn model_ready(kind: Kind, dir: &Path) -> bool { kind.files().iter().all(|f| dir.join(f).is_file()) }

// ---------------------------------------------------------------- download
fn sys32(exe: &str) -> PathBuf { PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into())).join("System32").join(exe) }

/// Fetch, verify, extract and move the model into `dest` (the temp folder sits next to it, so the final step is one rename).
pub fn download_model(kind: Kind, dest: &Path) -> Result<(), String> {
    if kind == Kind::High { return download_high(dest); }
    let root = dest.parent().ok_or("bad destination")?; std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let tmp = root.join(".download"); let _ = std::fs::remove_dir_all(&tmp); std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let res = (|| {
        let arc = tmp.join("model.tar.bz2"); let url = crate::proto::env("VOICE_URL").unwrap_or_else(|| MODEL_URL.into());
        let st = Command::new(sys32("curl.exe")).args(["-fL", "--retry", "2", "-sS", "-o"]).arg(&arc).arg(&url).stdin(Stdio::null()).creation_flags_nw().status().map_err(|e| format!("curl を起動できません: {e}"))?;
        if !st.success() { return Err("ダウンロードに失敗しました（ネットワークを確認してください）".to_string()); }
        let len = std::fs::metadata(&arc).map_err(|e| e.to_string())?.len();
        if len != MODEL_BYTES { return Err(format!("ダウンロードの大きさが違います（{len} / {MODEL_BYTES}）")); }
        if sha256_file(&arc)? != MODEL_SHA256 { return Err("ダウンロードの内容が想定と違います（sha256 不一致）。取り込みを中止しました".into()); }
        let out = tmp.join("x"); std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        let st = Command::new(sys32("tar.exe")).arg("-xjf").arg(&arc).arg("-C").arg(&out).stdin(Stdio::null()).creation_flags_nw().status().map_err(|e| format!("tar を起動できません: {e}"))?;
        if !st.success() { return Err("展開に失敗しました".into()); }
        let inner = std::fs::read_dir(&out).map_err(|e| e.to_string())?.filter_map(|e| e.ok()).map(|e| e.path()).find(|p| model_ready(Kind::Light, p)).ok_or("モデルのファイルが見つかりません")?;
        let _ = std::fs::remove_dir_all(dest);
        std::fs::rename(&inner, dest).map_err(|e| e.to_string())
    })();
    let _ = std::fs::remove_dir_all(&tmp); res
}
/// prod80: the three Whisper files, one by one: size and sha256 must match what Hugging Face publishes, or nothing is installed.
/// HACHIWARE_VOICE_HIGH_BASE (tests) replaces the base URL, e.g. a file:// folder holding the same files; the pins still apply.
fn download_high(dest: &Path) -> Result<(), String> {
    let root = dest.parent().ok_or("bad destination")?; std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let tmp = root.join(".download-high"); let _ = std::fs::remove_dir_all(&tmp); std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let res = (|| {
        let base = crate::proto::env("VOICE_HIGH_BASE").unwrap_or_else(|| HIGH_BASE.into());
        for (name, bytes, sha) in HIGH_FILES {
            let f = tmp.join(name);
            let st = Command::new(sys32("curl.exe")).args(["-fL", "--retry", "2", "-sS", "-o"]).arg(&f).arg(format!("{}/{name}", base.trim_end_matches('/'))).stdin(Stdio::null()).creation_flags_nw().status().map_err(|e| format!("curl を起動できません: {e}"))?;
            if !st.success() { return Err("ダウンロードに失敗しました（ネットワークを確認してください）".to_string()); }
            let len = std::fs::metadata(&f).map_err(|e| e.to_string())?.len();
            if len != bytes { return Err(format!("ダウンロードの大きさが違います（{name}: {len} / {bytes}）")); }
            if sha256_file(&f)? != sha { return Err(format!("ダウンロードの内容が想定と違います（{name}: sha256 不一致）。取り込みを中止しました")); }
        }
        let _ = std::fs::remove_dir_all(dest);
        std::fs::rename(&tmp, dest).map_err(|e| e.to_string())
    })();
    let _ = std::fs::remove_dir_all(&tmp); res
}
trait NoWin { fn creation_flags_nw(&mut self) -> &mut Self; }
impl NoWin for Command { fn creation_flags_nw(&mut self) -> &mut Self { use std::os::windows::process::CommandExt; self.creation_flags(NO_WINDOW) } }

/// sha256 of a file, streamed (the archive is 163 MB). No dependency: FIPS 180-4.
pub fn sha256_file(p: &Path) -> Result<String, String> {
    use std::io::Read; let mut f = std::fs::File::open(p).map_err(|e| e.to_string())?; let mut h = Sha256::new(); let mut buf = vec![0u8; 1 << 20];
    loop { let n = f.read(&mut buf).map_err(|e| e.to_string())?; if n == 0 { break; } h.update(&buf[..n]); } Ok(h.hex())
}
const K: [u32; 64] = [0x428a2f98,0x71374491,0xb5c0fbcf,0xe9b5dba5,0x3956c25b,0x59f111f1,0x923f82a4,0xab1c5ed5,0xd807aa98,0x12835b01,0x243185be,0x550c7dc3,0x72be5d74,0x80deb1fe,0x9bdc06a7,0xc19bf174,0xe49b69c1,0xefbe4786,0x0fc19dc6,0x240ca1cc,0x2de92c6f,0x4a7484aa,0x5cb0a9dc,0x76f988da,0x983e5152,0xa831c66d,0xb00327c8,0xbf597fc7,0xc6e00bf3,0xd5a79147,0x06ca6351,0x14292967,0x27b70a85,0x2e1b2138,0x4d2c6dfc,0x53380d13,0x650a7354,0x766a0abb,0x81c2c92e,0x92722c85,0xa2bfe8a1,0xa81a664b,0xc24b8b70,0xc76c51a3,0xd192e819,0xd6990624,0xf40e3585,0x106aa070,0x19a4c116,0x1e376c08,0x2748774c,0x34b0bcb5,0x391c0cb3,0x4ed8aa4a,0x5b9cca4f,0x682e6ff3,0x748f82ee,0x78a5636f,0x84c87814,0x8cc70208,0x90befffa,0xa4506ceb,0xbef9a3f7,0xc67178f2];
pub struct Sha256 { s: [u32; 8], buf: Vec<u8>, len: u64 }
impl Sha256 {
    pub fn new() -> Self { Sha256 { s: [0x6a09e667,0xbb67ae85,0x3c6ef372,0xa54ff53a,0x510e527f,0x9b05688c,0x1f83d9ab,0x5be0cd19], buf: vec![], len: 0 } }
    pub fn update(&mut self, d: &[u8]) { self.len += d.len() as u64; self.buf.extend_from_slice(d); let n = self.buf.len() / 64 * 64; let blocks: Vec<u8> = self.buf.drain(..n).collect(); for c in blocks.chunks(64) { self.block(c); } }
    fn block(&mut self, c: &[u8]) {
        let mut w = [0u32; 64]; for i in 0..16 { w[i] = u32::from_be_bytes([c[4*i], c[4*i+1], c[4*i+2], c[4*i+3]]); }
        for i in 16..64 { let (a, b) = (w[i-15], w[i-2]); w[i] = w[i-16].wrapping_add(a.rotate_right(7) ^ a.rotate_right(18) ^ (a >> 3)).wrapping_add(w[i-7]).wrapping_add(b.rotate_right(17) ^ b.rotate_right(19) ^ (b >> 10)); }
        let mut v = self.s;
        for i in 0..64 {
            let t1 = v[7].wrapping_add(v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25)).wrapping_add((v[4] & v[5]) ^ (!v[4] & v[6])).wrapping_add(K[i]).wrapping_add(w[i]);
            let t2 = (v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22)).wrapping_add((v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]));
            v = [t1.wrapping_add(t2), v[0], v[1], v[2], v[3].wrapping_add(t1), v[4], v[5], v[6]];
        }
        for i in 0..8 { self.s[i] = self.s[i].wrapping_add(v[i]); }
    }
    pub fn hex(mut self) -> String {
        let bits = self.len * 8; let mut pad = vec![0x80u8]; while (self.buf.len() + pad.len()) % 64 != 56 { pad.push(0); } pad.extend_from_slice(&bits.to_be_bytes());
        let l = self.len; self.update(&pad); self.len = l; self.s.iter().map(|x| format!("{x:08x}")).collect()
    }
}

// ---------------------------------------------------------------- audio -> 16 kHz mono -> text
/// A PCM16 / float32 RIFF WAVE of any rate and channel count -> (mono f32 in -1..1, sample rate). Channels are averaged.
pub fn read_wav(p: &Path) -> Result<(Vec<f32>, u32), String> {
    let b = std::fs::read(p).map_err(|e| e.to_string())?;
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" { return Err("WAV ではありません".into()); }
    let (mut i, mut fmt, mut data) = (12usize, None, None);
    while i + 8 <= b.len() {
        let sz = u32::from_le_bytes([b[i+4], b[i+5], b[i+6], b[i+7]]) as usize; let body = i + 8; let end = (body + sz).min(b.len());
        match &b[i..i+4] { b"fmt " if end - body >= 16 => fmt = Some((u16::from_le_bytes([b[body], b[body+1]]), u16::from_le_bytes([b[body+2], b[body+3]]) as usize, u32::from_le_bytes([b[body+4], b[body+5], b[body+6], b[body+7]]), u16::from_le_bytes([b[body+14], b[body+15]]))), b"data" => data = Some(&b[body..end]), _ => {} }
        i = body + sz + (sz & 1);
    }
    let ((tag, ch, rate, bits), d) = (fmt.ok_or("fmt がありません")?, data.ok_or("data がありません")?);
    let ch = ch.max(1); let ps: Vec<f32> = match (tag, bits) {
        (1, 16) => d.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect(),
        (3, 32) => d.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect(),
        _ => return Err(format!("未対応の WAV 形式です（tag {tag}, {bits} bit）")),
    };
    Ok((ps.chunks_exact(ch).map(|f| f.iter().sum::<f32>() / ch as f32).collect(), rate))
}
/// mono samples at `rate` -> 16 kHz (what the model wants)
pub fn to_16k(x: &[f32], rate: u32) -> Vec<f32> {
    if rate == 16_000 { return x.to_vec(); }
    sherpa_onnx::LinearResampler::create(rate as i32, 16_000).map(|r| r.resample(x, true)).unwrap_or_default()
}
/// SenseVoice prefixes language / emotion tags (<|ja|><|NEUTRAL|>...) when asked for raw text; they must never reach the chat box.
pub fn clean_text(t: &str) -> String {
    let mut o = String::new(); let mut rest = t;
    while let Some(a) = rest.find("<|") { o.push_str(&rest[..a]); rest = match rest[a..].find("|>") { Some(e) => &rest[a + e + 2..], None => "" }; }
    o.push_str(rest); o.trim().to_string()
}
/// seconds of audio below which a recording is treated as "nothing was said"
pub fn too_short(pcm: &[f32]) -> bool { pcm.len() < 16_000 / 4 }

pub fn recognizer(kind: Kind, dir: &Path) -> Result<sherpa_onnx::OfflineRecognizer, String> {
    use sherpa_onnx::*; let mut c = OfflineRecognizerConfig::default(); let p = |f: &str| Some(dir.join(f).to_string_lossy().to_string());
    match kind {
        Kind::Light => { c.model_config.sense_voice = OfflineSenseVoiceModelConfig { model: p("model.int8.onnx"), language: Some("auto".into()), use_itn: true }; c.model_config.tokens = p("tokens.txt"); }
        // prod80: Japanese is fixed (no language guessing), plain transcription (never translate)
        Kind::High => { c.model_config.whisper = OfflineWhisperModelConfig { encoder: p("turbo-encoder.int8.onnx"), decoder: p("turbo-decoder.int8.onnx"), language: Some("ja".into()), task: Some("transcribe".into()), ..Default::default() }; c.model_config.tokens = p("turbo-tokens.txt"); }
    }
    c.model_config.num_threads = 4;
    OfflineRecognizer::create(&c).ok_or_else(|| "認識モデルを読み込めませんでした".to_string())
}
fn decode_one(r: &sherpa_onnx::OfflineRecognizer, pcm16k: &[f32]) -> String {
    let s = r.create_stream(); s.accept_waveform(16_000, pcm16k); r.decode(&s); s.get_result().map(|x| clean_text(&x.text)).unwrap_or_default()
}
/// root-mean-square of the samples; below this a Whisper window is treated as silence (it invents sentences from near-silence)
const SILENT_RMS: f32 = 0.003;
pub fn rms(x: &[f32]) -> f32 { if x.is_empty() { 0.0 } else { (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt() } }
/// Cut a recording into pieces of at most WHISPER_MAX samples; each cut falls on the quietest 100 ms of the last 4 s before the limit.
pub fn split_for_whisper(pcm: &[f32]) -> Vec<&[f32]> {
    let (mut out, mut rest) = (vec![], pcm);
    while rest.len() > WHISPER_MAX {
        let lo = WHISPER_MAX - 4 * 16_000; let mut best = (f32::MAX, WHISPER_MAX);
        let mut i = lo; while i + 1_600 <= WHISPER_MAX { let e = rms(&rest[i..i + 1_600]); if e < best.0 { best = (e, i + 800); } i += 800; }
        out.push(&rest[..best.1]); rest = &rest[best.1..];
    }
    out.push(rest); out
}
pub fn decode(kind: Kind, r: &sherpa_onnx::OfflineRecognizer, pcm16k: &[f32]) -> String {
    match kind {
        Kind::Light => decode_one(r, pcm16k),
        Kind::High => split_for_whisper(pcm16k).into_iter().filter(|c| rms(c) >= SILENT_RMS).map(|c| decode_one(r, c)).collect::<Vec<_>>().concat(),
    }
}
/// The whole pipeline for a file, with no microphone: any WAV -> mono -> 16 kHz -> recognizer -> text (used by --voice-wav and the tests).
pub fn transcribe_wav(kind: Kind, dir: &Path, wav: &Path) -> Result<String, String> {
    let (x, rate) = read_wav(wav)?; Ok(decode(kind, &recognizer(kind, dir)?, &to_16k(&x, rate)))
}

/// One long-lived worker owns the recognizer (loaded on the first job, ~0.7 s), so the window thread never waits for the model.
pub struct Engine { tx: Sender<(Vec<f32>, Box<dyn FnOnce(Result<String, String>) + Send>)> }
impl Engine {
    pub fn spawn(kind: Kind, dir: PathBuf) -> Engine {
        let (tx, rx) = channel::<(Vec<f32>, Box<dyn FnOnce(Result<String, String>) + Send>)>();
        std::thread::spawn(move || { let mut rec = None; for (pcm, done) in rx { if rec.is_none() { match recognizer(kind, &dir) { Ok(r) => rec = Some(r), Err(e) => { done(Err(e)); continue; } } } done(Ok(decode(kind, rec.as_ref().unwrap(), &pcm))); } });
        Engine { tx }
    }
    pub fn recognize(&self, pcm16k: Vec<f32>, done: impl FnOnce(Result<String, String>) + Send + 'static) { if let Err(e) = self.tx.send((pcm16k, Box::new(done))) { (e.0 .1)(Err("音声入力の処理が止まっています".into())); } }
}

// ---------------------------------------------------------------- microphone (waveIn, 16 kHz mono PCM16, the OS converts)
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
/// prod77: loudness of a chunk as 0..1 (RMS, then a sqrt curve so ordinary speech lands mid-scale and silence stays 0)
pub fn level_of(x: &[f32]) -> f32 { if x.is_empty() { return 0.0; } ((x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt() * 4.0).sqrt().min(1.0) }
pub struct Recorder { stop: Arc<AtomicBool>, lvl: Arc<AtomicU32>, th: Option<std::thread::JoinHandle<Vec<f32>>> }
impl Drop for Recorder { fn drop(&mut self) { self.stop.store(true, Ordering::Relaxed); } } // a recorder that is dropped (not stopped) must release the microphone
impl Recorder {
    /// Opens the default input device. Err = a sentence for the user (no device / blocked by the privacy setting / in use).
    pub fn start() -> Result<Recorder, String> {
        use windows::Win32::Media::Audio::*;
        let (ready_tx, ready_rx) = channel::<Result<(), String>>(); let stop = Arc::new(AtomicBool::new(false)); let st = stop.clone(); let lvl = Arc::new(AtomicU32::new(0)); let lv = lvl.clone();
        let th = std::thread::spawn(move || unsafe {
            let fmt = WAVEFORMATEX { wFormatTag: WAVE_FORMAT_PCM as u16, nChannels: 1, nSamplesPerSec: 16_000, nAvgBytesPerSec: 32_000, nBlockAlign: 2, wBitsPerSample: 16, cbSize: 0 };
            let mut h = HWAVEIN::default();
            let r = waveInOpen(Some(&mut h), WAVE_MAPPER, &fmt, None, None, CALLBACK_NULL);
            if r != 0 { let _ = ready_tx.send(Err(open_error(r))); return vec![]; }
            const CHUNK: usize = 1600 * 2; // 100 ms
            let mut bufs: Vec<Vec<u8>> = (0..4).map(|_| vec![0u8; CHUNK]).collect();
            let mut hdrs: Vec<WAVEHDR> = bufs.iter_mut().map(|b| WAVEHDR { lpData: windows::core::PSTR(b.as_mut_ptr()), dwBufferLength: CHUNK as u32, ..Default::default() }).collect();
            let hs = std::mem::size_of::<WAVEHDR>() as u32;
            for x in hdrs.iter_mut() { waveInPrepareHeader(h, x, hs); waveInAddBuffer(h, x, hs); }
            if waveInStart(h) != 0 { let _ = ready_tx.send(Err("マイクを開始できませんでした".into())); waveInClose(h); return vec![]; }
            let _ = ready_tx.send(Ok(()));
            let mut pcm: Vec<f32> = vec![];
            let drain = |hdrs: &mut Vec<WAVEHDR>, pcm: &mut Vec<f32>, requeue: bool| {
                for x in hdrs.iter_mut() { if x.dwFlags & WHDR_DONE != 0 {
                    let n = x.dwBytesRecorded as usize; let d = std::slice::from_raw_parts(x.lpData.0 as *const u8, n);
                    let from = pcm.len(); pcm.extend(d.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0)); lv.store(level_of(&pcm[from..]).to_bits(), Ordering::Relaxed);
                    x.dwFlags &= !WHDR_DONE; x.dwBytesRecorded = 0; if requeue { waveInAddBuffer(h, x, hs); } } }
            };
            while !st.load(Ordering::Relaxed) && pcm.len() < MAX_SECS * 16_000 { std::thread::sleep(std::time::Duration::from_millis(40)); drain(&mut hdrs, &mut pcm, true); }
            waveInStop(h); waveInReset(h); drain(&mut hdrs, &mut pcm, false); // Reset hands back the partly filled buffer too
            for x in hdrs.iter_mut() { waveInUnprepareHeader(h, x, hs); } waveInClose(h);
            pcm
        });
        match ready_rx.recv() { Ok(Ok(())) => Ok(Recorder { stop, lvl, th: Some(th) }), Ok(Err(e)) => { let _ = th.join(); Err(e) } Err(_) => Err("マイクを開けませんでした".into()) }
    }
    /// Latest input level 0..1 (updated every ~100 ms chunk); the UI's timer reads it while listening.
    pub fn level(&self) -> f32 { f32::from_bits(self.lvl.load(Ordering::Relaxed)) }
    /// The capture thread itself stops at MAX_SECS; the UI's own timer then collects the recording.
    pub fn stop(mut self) -> Vec<f32> { self.stop.store(true, Ordering::Relaxed); self.th.take().map(|t| t.join().unwrap_or_default()).unwrap_or_default() }
}
fn open_error(code: u32) -> String {
    match code { 2 | 6 => "マイクが見つかりません（接続を確認してください）".into(), 4 => "マイクを他のアプリが使用中です".into(), _ => "マイクを開けませんでした（Windows の設定 > プライバシー > マイク で許可してください／他のアプリが使用中の可能性があります）".into() }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn sha256_known_vectors() {
        let mut h = Sha256::new(); h.update(b"abc"); assert_eq!(h.hex(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let mut h = Sha256::new(); h.update(&vec![b'a'; 1_000_000]); assert_eq!(h.hex(), "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
        assert_eq!(Sha256::new().hex(), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    }
    #[test] fn level_follows_loudness() {
        let sine = |a: f32| -> Vec<f32> { (0..1600).map(|i| a * (i as f32 * 0.3).sin()).collect() };
        assert_eq!(level_of(&[]), 0.0); assert_eq!(level_of(&vec![0.0; 1600]), 0.0);
        let (q, n, l) = (level_of(&sine(0.01)), level_of(&sine(0.1)), level_of(&sine(0.9))); assert!(q < n && n < l && l <= 1.0 && q < 0.25 && n > 0.3, "{q} {n} {l}");
    }
    #[test] fn sensevoice_tags_never_reach_the_chat_box() {
        assert_eq!(clean_text("<|ja|><|NEUTRAL|><|Speech|><|withitn|>こんにちは。"), "こんにちは。");
        assert_eq!(clean_text("  plain text "), "plain text"); assert_eq!(clean_text("<|ja|>"), ""); assert_eq!(clean_text("a<|x"), "a");
    }
    fn wav(path: &Path, rate: u32, ch: u16, frames: &[Vec<i16>]) {
        let data: Vec<u8> = frames.iter().flatten().flat_map(|s| s.to_le_bytes()).collect();
        let mut b = b"RIFF".to_vec(); b.extend((36 + data.len() as u32).to_le_bytes()); b.extend(b"WAVEfmt "); b.extend(16u32.to_le_bytes()); b.extend(1u16.to_le_bytes()); b.extend(ch.to_le_bytes());
        b.extend(rate.to_le_bytes()); b.extend((rate * ch as u32 * 2).to_le_bytes()); b.extend((ch * 2).to_le_bytes()); b.extend(16u16.to_le_bytes()); b.extend(b"data"); b.extend((data.len() as u32).to_le_bytes()); b.extend(data);
        std::fs::write(path, b).unwrap();
    }
    /// 48 kHz stereo (left = 8192, right = 0) of exactly one second -> mono 0.125 -> 16 000 samples at 16 kHz
    #[test] fn wav_any_rate_and_channels_becomes_16k_mono() {
        let p = std::env::temp_dir().join("hachiware-voice-test.wav"); wav(&p, 48_000, 2, &(0..48_000).map(|_| vec![8192i16, 0]).collect::<Vec<_>>());
        let (x, rate) = read_wav(&p).unwrap(); assert_eq!((rate, x.len()), (48_000, 48_000)); assert!(x.iter().all(|v| (v - 0.125).abs() < 1e-4));
        let y = to_16k(&x, rate); assert!((y.len() as i64 - 16_000).abs() < 40, "len {}", y.len()); assert!((y[8_000] - 0.125).abs() < 0.01);
        assert_eq!(to_16k(&x[..160], 16_000).len(), 160); assert!(read_wav(Path::new("Cargo.toml")).is_err()); let _ = std::fs::remove_file(p);
    }
    #[test] fn a_missing_model_is_not_ready_and_never_loads() {
        let d = std::env::temp_dir().join("hachiware-no-voice-model"); for k in [Kind::Light, Kind::High] { assert!(!model_ready(k, &d)); assert!(recognizer(k, &d).is_err()); }
        assert!(Kind::Light.dir().ends_with("voice\\sensevoice") || Kind::Light.dir().ends_with("voice/sensevoice")); assert_ne!(Kind::Light.dir(), Kind::High.dir());
        assert_eq!((Kind::from_cfg("high"), Kind::from_cfg("light"), Kind::from_cfg(""), Kind::from_cfg("x")), (Kind::High, Kind::Light, Kind::Light, Kind::Light));
    }
    #[test] fn long_recordings_are_cut_at_quiet_points_and_lose_nothing() {
        let n = 70 * 16_000; let mut x: Vec<f32> = (0..n).map(|i| 0.3 * ((i as f32) * 0.05).sin()).collect();
        for v in &mut x[25 * 16_000..25 * 16_000 + 3_200] { *v = 0.0; } // a 200 ms pause at 25 s
        let parts = split_for_whisper(&x); assert_eq!(parts.iter().map(|p| p.len()).sum::<usize>(), n);
        assert!(parts.iter().all(|p| p.len() <= WHISPER_MAX) && parts.len() == 3, "{:?}", parts.iter().map(|p| p.len()).collect::<Vec<_>>());
        assert!((parts[0].len() as i64 - 25 * 16_000 - 1_600).abs() < 1_700, "first cut should land in the pause, got {}", parts[0].len());
        assert_eq!(split_for_whisper(&x[..16_000]).len(), 1); assert_eq!(split_for_whisper(&[]).len(), 1);
    }
    #[test] fn near_silence_is_below_the_whisper_guard() {
        assert!(rms(&vec![0.0005; 16_000]) < SILENT_RMS && rms(&vec![0.02; 16_000]) >= SILENT_RMS && rms(&[]) == 0.0);
    }
    /// device smoke (HACHIWARE_VOICE_TEST_MIC=1): opens the default microphone for ~2 s and stops it. Prints only the sample count and peak; nothing is stored.
    /// With no usable device it exercises the error path and prints the message instead. It says nothing about recognition quality of a real voice.
    #[test] fn microphone_device_smoke() {
        if std::env::var("HACHIWARE_VOICE_TEST_MIC").is_err() { eprintln!("SKIP microphone_device_smoke: set HACHIWARE_VOICE_TEST_MIC=1"); return; }
        match Recorder::start() {
            Ok(r) => { std::thread::sleep(std::time::Duration::from_secs(2)); let x = r.stop(); let peak = x.iter().fold(0f32, |a, v| a.max(v.abs()));
                eprintln!("MIC-SMOKE opened: {} samples (~{:.1}s), peak {:.3}", x.len(), x.len() as f32 / 16_000.0, peak); assert!(x.len() > 16_000 && x.len() < 48_000, "{}", x.len()); }
            Err(e) => eprintln!("MIC-SMOKE no device: {e}"),
        }
    }
    /// the whole offline pipeline on a real recording; needs the model, so it only runs when HACHIWARE_VOICE_TEST_MODEL points at it (SKIP is loud)
    #[test] fn japanese_wav_becomes_text() {
        let Ok(m) = std::env::var("HACHIWARE_VOICE_TEST_MODEL") else { eprintln!("SKIP japanese_wav_becomes_text: set HACHIWARE_VOICE_TEST_MODEL=<model dir>"); return };
        let m = PathBuf::from(m); let ja = m.join("test_wavs").join("ja.wav");
        let t = transcribe_wav(Kind::Light, &m, &ja).unwrap(); assert!(t.contains("弁当") && t.contains("パン"), "got {t}");
        // the same speech as 48 kHz stereo must give the same words (this is what exercises the conversion)
        let (x, _) = read_wav(&ja).unwrap(); let up: Vec<Vec<i16>> = x.iter().flat_map(|v| { let s = (v * 32767.0) as i16; [vec![s, s], vec![s, s], vec![s, s]] }).collect();
        let p = std::env::temp_dir().join("hachiware-ja-48k.wav"); wav(&p, 48_000, 2, &up);
        let t2 = transcribe_wav(Kind::Light, &m, &p).unwrap(); assert!(t2.contains("弁当") && t2.contains("パン"), "got {t2}"); let _ = std::fs::remove_file(p);
        let e = Engine::spawn(Kind::Light, m.clone()); let (tx, rx) = channel(); e.recognize(to_16k(&x, 16_000), move |r| { let _ = tx.send(r); });
        assert!(rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap().unwrap().contains("パン"));
    }
    /// prod80: the same Japanese recording through Whisper (HACHIWARE_VOICE_TEST_HIGH = the whisper folder, HACHIWARE_VOICE_TEST_MODEL = the SenseVoice folder for ja.wav)
    #[test] fn japanese_wav_becomes_text_with_whisper() {
        let (Ok(h), Ok(m)) = (std::env::var("HACHIWARE_VOICE_TEST_HIGH"), std::env::var("HACHIWARE_VOICE_TEST_MODEL")) else { eprintln!("SKIP japanese_wav_becomes_text_with_whisper: set HACHIWARE_VOICE_TEST_HIGH and HACHIWARE_VOICE_TEST_MODEL"); return };
        let ja = PathBuf::from(m).join("test_wavs").join("ja.wav"); let t = transcribe_wav(Kind::High, Path::new(&h), &ja).unwrap(); eprintln!("WHISPER ja.wav -> {t}");
        assert!(t.contains("弁当") && t.contains("パン"), "got {t}");
        let (x, _) = read_wav(&ja).unwrap(); let long: Vec<f32> = (0..5).flat_map(|_| x.iter().copied().chain(std::iter::repeat(0.0).take(16_000))).collect(); // > 30 s is cut and joined
        let r = recognizer(Kind::High, Path::new(&h)).unwrap(); let t3 = decode(Kind::High, &r, &long); eprintln!("WHISPER x3 ({:.1}s) -> {t3}", long.len() as f32 / 16_000.0); assert!(t3.matches("パン").count() >= 2, "each 28 s piece is read on its own, so a 41 s recording gives at least two readings: {t3}"); // (Whisper itself collapses a repeated sentence inside one window)
        assert_eq!(decode(Kind::High, &r, &vec![0.0005; 16_000 * 5]), ""); // near-silence never reaches the decoder
    }
}
