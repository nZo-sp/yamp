//! Lists capture sources and records a few seconds to a 16-bit WAV.
//!
//! `cargo run -p yamp-audio --example record [list | <source id> [seconds] [out.wav]]`
//! With no source id, records the loopback (monitor) of the default output.

use std::io::{Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use yamp_audio::capture::{self, Capture, CaptureEvent};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let sources = capture::list_sources().expect("sources");
    for s in &sources {
        println!("{:8} {}  [{}]", format!("{:?}", s.kind), s.id, s.name);
    }
    let default = capture::default_source();
    println!("default: {default:?}");
    if args.first().map(String::as_str) == Some("list") {
        return;
    }
    let source = match args.first().filter(|a| *a != "default") {
        Some(id) => id.clone(),
        None => default.expect("no default source"),
    };
    let secs: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(10);
    let path = args.get(2).cloned().unwrap_or_else(|| "record.wav".into());

    let samples = Arc::new(Mutex::new(Vec::<f32>::new()));
    let sink = samples.clone();
    let capture = Capture::start(&source, move |ev| match ev {
        CaptureEvent::Data(d) => sink.lock().unwrap().extend_from_slice(d),
        CaptureEvent::Error(e) => eprintln!("capture error: {e}"),
    })
    .expect("start capture");
    let format = capture.format();
    println!("recording {source} {format:?} for {secs}s -> {path}");
    std::thread::sleep(Duration::from_secs(secs));
    let dropped = capture.dropped_frames();
    drop(capture);

    let samples = samples.lock().unwrap();
    let frames = samples.len() / usize::from(format.channels);
    let peak = samples.iter().fold(0f32, |m, s| m.max(s.abs()));
    println!(
        "frames {frames} ({:.2}s), dropped {dropped}, peak {peak:.4}",
        frames as f64 / f64::from(format.sample_rate)
    );
    write_wav(&path, format.sample_rate, format.channels, &samples).expect("write wav");
}

fn write_wav(path: &str, rate: u32, channels: u16, samples: &[f32]) -> std::io::Result<()> {
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    let data_len = (samples.len() * 2) as u32;
    f.write_all(b"RIFF")?;
    f.write_all(&(36 + data_len).to_le_bytes())?;
    f.write_all(b"WAVEfmt ")?;
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?;
    f.write_all(&channels.to_le_bytes())?;
    f.write_all(&rate.to_le_bytes())?;
    f.write_all(&(rate * channels as u32 * 2).to_le_bytes())?;
    f.write_all(&(channels * 2).to_le_bytes())?;
    f.write_all(&16u16.to_le_bytes())?;
    f.write_all(b"data")?;
    f.write_all(&data_len.to_le_bytes())?;
    for s in samples {
        f.write_all(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())?;
    }
    f.seek(SeekFrom::Start(0))?;
    f.flush()
}
