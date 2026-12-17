//! Plays one file through the default device: `cargo run --example play <file> [volume]`.

use std::sync::mpsc;
use std::time::Duration;

use yamp_audio::{Engine, EngineEvent};

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(path) = args.next() else {
        eprintln!("usage: play <file> [volume 0-100]");
        std::process::exit(2);
    };
    let volume = args.next().and_then(|v| v.parse().ok()).unwrap_or(70);

    let (tx, rx) = mpsc::channel();
    let engine = Engine::with_cpal(None, volume, 0.0, move |ev| {
        let _ = tx.send(ev);
    })
    .unwrap_or_else(|e| fail(e));
    println!("output: {:?}", engine.output_spec());
    let info = engine.load(path.as_ref(), true).unwrap_or_else(|e| fail(e));
    println!(
        "source: {:?}, duration: {:?} ms",
        info.source, info.duration_ms
    );

    loop {
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(EngineEvent::TrackEnded) => break,
            Ok(EngineEvent::Error(e)) => eprintln!("\nerror: {e}"),
            Ok(EngineEvent::OutputChanged(o)) => eprintln!("\noutput: {o:?}"),
            Ok(EngineEvent::EqHeadroomChanged) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let ms = engine.position_ms();
                print!(
                    "\r{:02}:{:02}.{}",
                    ms / 60_000,
                    ms / 1000 % 60,
                    ms / 100 % 10
                );
                use std::io::Write;
                let _ = std::io::stdout().flush();
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    println!("\ndone");
}

fn fail(e: yamp_audio::Error) -> ! {
    eprintln!("error: {e}");
    std::process::exit(1);
}
