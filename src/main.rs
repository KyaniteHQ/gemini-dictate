//! Push-to-talk dictation with Gemini Transcribe Live.
//!
//! Hold the hotkey and speak. The text is typed at the cursor while you speak.
//! Release the key to finish. The text is then corrected to the final transcript.
//! Press the hotkey twice to dictate hands-free. Press it once more to finish.
//!
//!   gemini-dictate                      Globe (fn) key, Smart mode
//!   gemini-dictate --key right_option   use another key (right_cmd, right_ctrl, f5)
//!   gemini-dictate --mode VERBATIM      keep filler words
//!   gemini-dictate --no-live            type only the final text
//!   gemini-dictate --file clip.pcm      no mic, no typing: stream a s16le mono PCM file and print
//!   gemini-dictate --file clip.pcm --rate 48000   the file's sample rate (default 16000)
//!
//! The API key is read from GEMINI_API_KEY or ~/.gemini_key.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::prelude::{Engine, BASE64_STANDARD};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio_tungstenite::tungstenite::Message;

const MODEL: &str = "gemini-transcribe-live-1";
const URL: &str = "wss://generativelanguage.googleapis.com/ws/\
    google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";
const TARGET_RATE: u32 = 16000;
const MIN_HOLD: Duration = Duration::from_millis(300);
/// Max gap between a short press and the next press.
const DOUBLE_PRESS: Duration = Duration::from_millis(500);
/// The API closes a session after 10 minutes.
const MAX_SESSION: Duration = Duration::from_secs(570);
const FINAL_TIMEOUT: Duration = Duration::from_secs(5);

type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

// ---------------------------------------------------------------- macOS keyboard API

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events: u64,
        callback: extern "C" fn(*mut c_void, u32, *mut c_void, *mut c_void) -> *mut c_void,
        user: *mut c_void,
    ) -> *mut c_void;
    fn CGEventTapEnable(tap: *mut c_void, enable: bool);
    fn CGEventGetIntegerValueField(event: *mut c_void, field: u32) -> i64;
    fn CGEventGetFlags(event: *mut c_void) -> u64;
    fn CGEventSetFlags(event: *mut c_void, flags: u64);
    fn CGEventCreateKeyboardEvent(source: *const c_void, keycode: u16, down: bool) -> *mut c_void;
    fn CGEventKeyboardSetUnicodeString(event: *mut c_void, length: usize, chars: *const u16);
    fn CGEventPost(tap: u32, event: *mut c_void);
    fn CGPreflightListenEventAccess() -> bool;
    fn CGRequestListenEventAccess() -> bool;
    fn CGPreflightPostEventAccess() -> bool;
    fn CGRequestPostEventAccess() -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFRunLoopCommonModes: *const c_void;
    fn CFMachPortCreateRunLoopSource(alloc: *const c_void, port: *mut c_void, order: isize) -> *mut c_void;
    fn CFRunLoopGetCurrent() -> *mut c_void;
    fn CFRunLoopAddSource(run_loop: *mut c_void, source: *mut c_void, mode: *const c_void);
    fn CFRunLoopRun();
    fn CFRelease(object: *const c_void);
}

const HID_EVENT_TAP: u32 = 0;
const SESSION_EVENT_TAP: u32 = 1;
const TAP_LISTEN_ONLY: u32 = 1;
const EVENT_KEY_DOWN: u32 = 10;
const EVENT_KEY_UP: u32 = 11;
const EVENT_FLAGS_CHANGED: u32 = 12;
const EVENT_TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
const EVENT_TAP_DISABLED_BY_USER: u32 = 0xFFFF_FFFF;
const FIELD_AUTOREPEAT: u32 = 8;
const FIELD_KEYCODE: u32 = 9;
const FIELD_SOURCE_PID: u32 = 41;
const KEYCODE_BACKSPACE: u16 = 51;
const KEYCODE_RETURN: u16 = 36;

/// A hotkey: its key code, and its modifier flag (0 for a normal key).
#[derive(Clone, Copy)]
struct HoldKey {
    code: i64,
    flag: u64,
}

fn hold_key(name: &str) -> Option<HoldKey> {
    let (code, flag) = match name {
        "globe" => (63, 0x80_0000),
        "right_option" => (61, 0x8_0000),
        "right_cmd" => (54, 0x10_0000),
        "right_ctrl" => (62, 0x4_0000),
        "f5" => (96, 0),
        _ => return None,
    };
    Some(HoldKey { code, flag })
}

enum KeyEvent {
    Down,
    Up,
    /// Another key was pressed.
    Other,
}

struct Tap {
    hold: HoldKey,
    events: UnboundedSender<KeyEvent>,
    port: AtomicPtr<c_void>,
}

static TAP: OnceLock<Tap> = OnceLock::new();

extern "C" fn on_key_event(_proxy: *mut c_void, kind: u32, event: *mut c_void, _user: *mut c_void) -> *mut c_void {
    let tap = TAP.get().expect("tap state is set before the tap is created");
    unsafe {
        if kind == EVENT_TAP_DISABLED_BY_TIMEOUT || kind == EVENT_TAP_DISABLED_BY_USER {
            CGEventTapEnable(tap.port.load(Ordering::Relaxed), true);
            return event;
        }
        if CGEventGetIntegerValueField(event, FIELD_SOURCE_PID) != 0 {
            return event; // typed by a program, for example by us
        }
        let is_hold_key = CGEventGetIntegerValueField(event, FIELD_KEYCODE) == tap.hold.code;
        let repeat = CGEventGetIntegerValueField(event, FIELD_AUTOREPEAT) != 0;
        let key_event = match kind {
            EVENT_FLAGS_CHANGED if is_hold_key && tap.hold.flag != 0 => {
                let down = CGEventGetFlags(event) & tap.hold.flag != 0;
                Some(if down { KeyEvent::Down } else { KeyEvent::Up })
            }
            EVENT_KEY_DOWN if is_hold_key && tap.hold.flag == 0 => (!repeat).then_some(KeyEvent::Down),
            EVENT_KEY_UP if is_hold_key && tap.hold.flag == 0 => Some(KeyEvent::Up),
            EVENT_KEY_DOWN => Some(KeyEvent::Other),
            _ => None,
        };
        if let Some(key_event) = key_event {
            let _ = tap.events.send(key_event);
        }
    }
    event
}

/// Listen to the keyboard on this thread. Does not return.
fn run_key_listener(hold: HoldKey, events: UnboundedSender<KeyEvent>) -> ! {
    let _ = TAP.set(Tap { hold, events, port: AtomicPtr::new(std::ptr::null_mut()) });
    let mask = 1u64 << EVENT_KEY_DOWN | 1 << EVENT_KEY_UP | 1 << EVENT_FLAGS_CHANGED;
    unsafe {
        let (listen, post) = (CGPreflightListenEventAccess(), CGPreflightPostEventAccess());
        println!("permissions: Input Monitoring {}, Accessibility {}",
                 if listen { "granted" } else { "MISSING" }, if post { "granted" } else { "MISSING" });
        if !listen {
            CGRequestListenEventAccess();
        }
        if !post {
            CGRequestPostEventAccess();
        }
        let mut told = false;
        let port = loop {
            let port = CGEventTapCreate(
                SESSION_EVENT_TAP, 0, TAP_LISTEN_ONLY, mask, on_key_event, std::ptr::null_mut());
            if !port.is_null() {
                break port;
            }
            if !told {
                println!("waiting for permission: System Settings > Privacy & Security > \
                          Input Monitoring and Accessibility");
                told = true;
            }
            std::thread::sleep(Duration::from_secs(3));
        };
        TAP.get().unwrap().port.store(port, Ordering::Relaxed);
        let source = CFMachPortCreateRunLoopSource(std::ptr::null(), port, 0);
        CFRunLoopAddSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
        CGEventTapEnable(port, true);
        println!("ready");
        CFRunLoopRun();
    }
    std::process::exit(1)
}

/// Press and release one key. With `character`, the key types that character.
fn tap_key(keycode: u16, character: Option<char>) {
    for down in [true, false] {
        unsafe {
            let event = CGEventCreateKeyboardEvent(std::ptr::null(), keycode, down);
            if event.is_null() {
                return;
            }
            // No modifiers: the hotkey is held now, and it must not change what we type.
            CGEventSetFlags(event, 0);
            if let Some(character) = character {
                let mut buffer = [0u16; 2];
                let units = character.encode_utf16(&mut buffer);
                CGEventKeyboardSetUnicodeString(event, units.len(), units.as_ptr());
            }
            CGEventPost(HID_EVENT_TAP, event);
            CFRelease(event);
        }
    }
    std::thread::sleep(Duration::from_millis(1));
}

/// Keep the text at the cursor equal to the newest text of the current session.
/// Each message is (session id, wanted text).
fn run_typer(texts: mpsc::Receiver<(u64, String)>) {
    let mut session = u64::MAX;
    let mut typed: Vec<char> = Vec::new();
    for (id, text) in texts {
        if id != session {
            session = id;
            typed.clear();
        }
        let target: Vec<char> = text.chars().collect();
        // Keep the common prefix. Delete the rest of the old text, then type the new rest.
        let keep = typed.iter().zip(&target).take_while(|(a, b)| a == b).count();
        for _ in keep..typed.len() {
            tap_key(KEYCODE_BACKSPACE, None);
        }
        for &character in &target[keep..] {
            if character == '\n' {
                tap_key(KEYCODE_RETURN, None);
            } else {
                tap_key(0, Some(character));
            }
        }
        typed = target;
    }
}

// ---------------------------------------------------------------- audio

enum Chunk {
    /// 16-bit little-endian mono PCM.
    Audio(Vec<u8>),
    /// The key was released at this time.
    End(Instant),
}

/// Converts mono samples to 16 kHz by averaging, and sends them in chunks of 40 ms or more.
struct Resampler {
    /// Input samples per output sample.
    step: f64,
    position: f64,
    sum: f32,
    count: u32,
    out_rate: u32,
    pending: Vec<u8>,
    chunks: UnboundedSender<Chunk>,
}

impl Resampler {
    fn new(in_rate: u32, chunks: UnboundedSender<Chunk>) -> Self {
        // A slower microphone is sent at its own rate.
        let out_rate = in_rate.min(TARGET_RATE);
        Resampler {
            step: in_rate as f64 / out_rate as f64,
            position: 0.0,
            sum: 0.0,
            count: 0,
            out_rate,
            pending: Vec::new(),
            chunks,
        }
    }

    fn push(&mut self, samples: impl Iterator<Item = f32>) {
        for sample in samples {
            self.sum += sample;
            self.count += 1;
            self.position += 1.0;
            if self.position >= self.step {
                self.position -= self.step;
                let value = (self.sum / self.count as f32).clamp(-1.0, 1.0);
                self.pending.extend(((value * 32767.0) as i16).to_le_bytes());
                self.sum = 0.0;
                self.count = 0;
            }
        }
        if self.pending.len() >= self.out_rate as usize / 25 * 2 {
            self.flush();
        }
    }

    fn flush(&mut self) {
        if !self.pending.is_empty() {
            let _ = self.chunks.send(Chunk::Audio(std::mem::take(&mut self.pending)));
        }
    }
}

/// Start the default microphone. Audio goes to `chunks` until the stream is dropped.
fn open_mic(chunks: UnboundedSender<Chunk>) -> Res<(cpal::Stream, Arc<Mutex<Resampler>>)> {
    let device = cpal::default_host().default_input_device().ok_or("no microphone found")?;
    let config = device.default_input_config()?;
    let channels = config.channels() as usize;
    let resampler = Arc::new(Mutex::new(Resampler::new(config.sample_rate(), chunks)));
    let on_error = |error: cpal::Error| eprintln!("microphone error: {error}");
    let shared = resampler.clone();
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => device.build_input_stream(
            config.into(),
            move |data: &[f32], _: &_| {
                let mono = data.chunks(channels).map(|frame| frame.iter().sum::<f32>() / channels as f32);
                shared.lock().unwrap().push(mono);
            },
            on_error,
            None,
        )?,
        cpal::SampleFormat::I16 => device.build_input_stream(
            config.into(),
            move |data: &[i16], _: &_| {
                let mono = data.chunks(channels).map(|frame| {
                    frame.iter().map(|&s| s as f32 / 32768.0).sum::<f32>() / channels as f32
                });
                shared.lock().unwrap().push(mono);
            },
            on_error,
            None,
        )?,
        other => return Err(format!("unsupported microphone sample format: {other:?}").into()),
    };
    stream.play()?;
    Ok((stream, resampler))
}

// ---------------------------------------------------------------- Gemini

/// Send the audio of one hold of the hotkey. Return (text, ms from key release to final text).
/// `on_interim` is called with each partial transcript while the user speaks.
async fn transcribe(
    key: &str,
    mode: &str,
    rate: u32,
    mut audio: UnboundedReceiver<Chunk>,
    mut on_interim: impl FnMut(&str),
) -> Res<(String, f64)> {
    // The third argument turns off Nagle's algorithm: small messages are sent at once.
    let (mut ws, _) =
        tokio_tungstenite::connect_async_with_config(format!("{URL}?key={key}"), None, true).await?;
    let setup = json!({"setup": {
        "model": format!("models/{MODEL}"),
        "generationConfig": {"responseModalities": ["TEXT"]},
        "realtimeInputConfig": {"automaticActivityDetection": {"disabled": true}},
        "inputAudioTranscription": {"mode": mode},
    }});
    ws.send(Message::text(setup.to_string())).await?;
    let reply = ws.next().await.ok_or("connection closed during setup")??;
    if let Message::Close(frame) = &reply {
        return Err(format!("setup refused: {frame:?}").into());
    }
    let reply: Value = serde_json::from_slice(&reply.into_data())?;
    if reply.get("setupComplete").is_none() {
        return Err(format!("setup failed: {reply}").into());
    }
    ws.send(Message::text(json!({"realtimeInput": {"activityStart": {}}}).to_string())).await?;

    let mime = format!("audio/pcm;rate={rate}");
    let (mut finals, mut interim) = (String::new(), String::new());
    let mut released: Option<Instant> = None;
    let mut deadline = tokio::time::Instant::now();
    loop {
        tokio::select! {
            // Audio recorded while the socket was connecting is already queued.
            // It is sent in a burst, then the queue drains at real-time speed.
            chunk = audio.recv(), if released.is_none() => match chunk {
                Some(Chunk::Audio(pcm)) => {
                    let data = BASE64_STANDARD.encode(pcm);
                    let message = json!({"realtimeInput": {"audio": {"data": data, "mimeType": mime}}});
                    ws.send(Message::text(message.to_string())).await?;
                }
                Some(Chunk::End(at)) => {
                    ws.send(Message::text(json!({"realtimeInput": {"activityEnd": {}}}).to_string())).await?;
                    released = Some(at);
                    deadline = tokio::time::Instant::now() + FINAL_TIMEOUT;
                }
                None => return Err("audio stopped without a key release".into()),
            },
            // No final arrived: fall back to the last interim.
            _ = tokio::time::sleep_until(deadline), if released.is_some() => break,
            message = ws.next() => {
                let message = match message {
                    Some(message) => message?,
                    None => break,
                };
                if !matches!(message, Message::Text(_) | Message::Binary(_)) {
                    if matches!(message, Message::Close(_)) {
                        break;
                    }
                    continue;
                }
                deadline = tokio::time::Instant::now() + FINAL_TIMEOUT;
                let message: Value = serde_json::from_slice(&message.into_data())?;
                let content = &message["serverContent"];
                if let Some(text) = content["interimInputTranscription"]["text"].as_str() {
                    interim = text.to_string();
                    if finals.is_empty() {
                        on_interim(&interim);
                    }
                }
                if let Some(text) = content["inputTranscription"]["text"].as_str() {
                    finals.push_str(text);
                }
                if content["generationComplete"] == true || content["turnComplete"] == true {
                    break;
                }
            }
        }
    }
    let (finals, interim) = (finals.trim(), interim.trim());
    let length = |text: &str| text.chars().count();
    let text = if interim.is_empty() {
        // No partial transcript means no speech was heard.
        // Smart mode still returns a final then, with text that nobody said.
        ""
    } else if finals.is_empty() || length(finals) > length(interim) * 3 / 2 + 20 {
        // A final that is much longer than the spoken words is invented too.
        interim
    } else {
        finals
    };
    let delay_ms = released.map_or(0.0, |at| at.elapsed().as_secs_f64() * 1000.0);
    Ok((text.to_string(), delay_ms))
}

// ---------------------------------------------------------------- hotkey sessions

struct Config {
    key: String,
    mode: String,
    live: bool,
}

/// One hold of the hotkey, while the microphone is on.
struct Recording {
    stream: cpal::Stream,
    resampler: Arc<Mutex<Resampler>>,
    chunks: UnboundedSender<Chunk>,
    pressed_at: Instant,
    cancelled: Arc<AtomicBool>,
}

fn start_recording(id: u64, config: &Arc<Config>, typer: &mpsc::Sender<(u64, String)>) -> Res<Recording> {
    let (chunks, audio) = unbounded_channel();
    let (stream, resampler) = open_mic(chunks.clone())?;
    let rate = resampler.lock().unwrap().out_rate;
    let cancelled = Arc::new(AtomicBool::new(false));
    tokio::spawn(finish(id, config.clone(), rate, audio, cancelled.clone(), typer.clone()));
    Ok(Recording { stream, resampler, chunks, pressed_at: Instant::now(), cancelled })
}

/// Stop the microphone. Return true if this was a short press that may start a double press.
fn stop_recording(recording: Recording, cancel: bool, latched: bool) -> bool {
    let now = Instant::now();
    let too_short = !latched && now - recording.pressed_at < MIN_HOLD;
    recording.cancelled.store(cancel || too_short, Ordering::Relaxed);
    drop(recording.stream);
    recording.resampler.lock().unwrap().flush();
    let _ = recording.chunks.send(Chunk::End(now));
    too_short && !cancel
}

/// Type the transcript of one recording.
async fn finish(
    id: u64,
    config: Arc<Config>,
    rate: u32,
    audio: UnboundedReceiver<Chunk>,
    cancelled: Arc<AtomicBool>,
    typer: mpsc::Sender<(u64, String)>,
) {
    let show = |text: String| {
        let _ = typer.send((id, text));
    };
    let on_interim = |text: &str| {
        if config.live && !cancelled.load(Ordering::Relaxed) {
            show(text.to_string());
        }
    };
    match transcribe(&config.key, &config.mode, rate, audio, on_interim).await {
        Err(error) => println!("error: {error}"),
        Ok(_) if cancelled.load(Ordering::Relaxed) => {
            show(String::new());
            println!("cancelled");
        }
        Ok((text, _)) if text.is_empty() => {
            show(String::new());
            println!("no speech heard");
        }
        Ok((text, delay_ms)) => {
            println!("{delay_ms:.0} ms after release, {} characters", text.chars().count());
            show(text + " ");
        }
    }
}

async fn run_hotkey(mut keys: UnboundedReceiver<KeyEvent>, config: Arc<Config>, typer: mpsc::Sender<(u64, String)>) {
    let mut recording: Option<Recording> = None;
    // Latched: a double press started this recording. It ends on the next press.
    let mut latched = false;
    let mut last_tap: Option<Instant> = None;
    let mut next_id = 0u64;
    loop {
        let event = match &recording {
            Some(active) if latched => {
                let left = MAX_SESSION.saturating_sub(active.pressed_at.elapsed());
                tokio::time::timeout(left, keys.recv()).await.unwrap_or(Some(KeyEvent::Down))
            }
            _ => keys.recv().await,
        };
        let Some(event) = event else { return };
        match (event, recording.take()) {
            (KeyEvent::Down, None) => {
                latched = last_tap.is_some_and(|at| at.elapsed() < DOUBLE_PRESS);
                next_id += 1;
                match start_recording(next_id, &config, &typer) {
                    Ok(started) => {
                        recording = Some(started);
                        println!("{}", if latched {
                            "listening hands-free, press the key again to finish..."
                        } else {
                            "listening..."
                        });
                    }
                    Err(error) => {
                        latched = false;
                        println!("error: {error}");
                    }
                }
            }
            (KeyEvent::Down, Some(active)) if latched => {
                stop_recording(active, false, true);
                latched = false;
            }
            (KeyEvent::Up, Some(active)) if !latched => {
                if stop_recording(active, false, false) {
                    last_tap = Some(Instant::now());
                }
            }
            // Another key while holding: this is a shortcut, not dictation.
            (KeyEvent::Other, Some(active)) if !latched => {
                stop_recording(active, true, false);
            }
            (_, unchanged) => recording = unchanged,
        }
    }
}

/// Feed a PCM file as a microphone would: audio starts before the socket is up.
async fn run_file(path: &str, file_rate: u32, config: &Config) -> Res<()> {
    let pcm = std::fs::read(path)?;
    let (chunks, audio) = unbounded_channel();
    let mut resampler = Resampler::new(file_rate, chunks.clone());
    let rate = resampler.out_rate;
    let feeder = tokio::spawn(async move {
        for block in pcm.chunks(file_rate as usize / 10 * 2) {
            let samples = block.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0);
            resampler.push(samples);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        resampler.flush();
        let _ = chunks.send(Chunk::End(Instant::now()));
    });
    let (text, delay_ms) = transcribe(&config.key, &config.mode, rate, audio, |_| {}).await?;
    feeder.await?;
    println!("{delay_ms:.0} ms after release: {text}");
    Ok(())
}

// ---------------------------------------------------------------- start-up

fn load_key() -> Res<String> {
    if let Ok(key) = std::env::var("GEMINI_API_KEY") {
        if !key.is_empty() {
            return Ok(key);
        }
    }
    let path = format!("{}/.gemini_key", std::env::var("HOME")?);
    let key = std::fs::read_to_string(&path).map_err(|error| format!("cannot read {path}: {error}"))?;
    Ok(key.trim().to_string())
}

fn usage() -> ! {
    eprintln!("usage: gemini-dictate [--key globe|right_option|right_cmd|right_ctrl|f5] \
               [--mode SMART|VERBATIM] [--no-live] [--file clip.pcm [--rate 16000]]");
    std::process::exit(2)
}

fn main() -> Res<()> {
    let (mut key_name, mut mode, mut live) = ("globe".to_string(), "SMART".to_string(), true);
    let (mut file, mut file_rate) = (None, TARGET_RATE);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--key" => key_name = args.next().unwrap_or_else(|| usage()),
            "--mode" => mode = args.next().unwrap_or_else(|| usage()),
            "--no-live" => live = false,
            "--file" => file = Some(args.next().unwrap_or_else(|| usage())),
            "--rate" => file_rate = args.next().and_then(|rate| rate.parse().ok()).unwrap_or_else(|| usage()),
            _ => usage(),
        }
    }
    let hold = hold_key(&key_name).unwrap_or_else(|| usage());
    if mode != "SMART" && mode != "VERBATIM" {
        usage();
    }
    let config = Arc::new(Config { key: load_key()?, mode, live });
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;

    if let Some(path) = file {
        return runtime.block_on(run_file(&path, file_rate, &config));
    }

    // Open the microphone once now, so macOS asks for the permission at start-up.
    let (silence, _) = unbounded_channel();
    match open_mic(silence) {
        Ok(_) => std::thread::sleep(Duration::from_millis(300)),
        Err(error) => println!("microphone error: {error}"),
    }

    let (key_events, keys) = unbounded_channel();
    let (typer, texts) = mpsc::channel();
    std::thread::spawn(move || run_typer(texts));
    println!("Hold {key_name} to dictate ({}). Press twice for hands-free.", config.mode);
    std::thread::spawn(move || runtime.block_on(run_hotkey(keys, config, typer)));
    run_key_listener(hold, key_events)
}
