//! The real models, which the repository does not hold. `DRAGGY_VOICE_MODELS` names a folder for them; `download`
//! fills it: `cargo test -p draggy-voice --features native --test native -- --ignored --test-threads=1 --nocapture`.
#![cfg(feature = "native")]

use std::path::PathBuf;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use draggy_models::download::{Cancel, ReqwestClient};
use draggy_voice::event::VoiceEvent;
use draggy_voice::hearing::Situation;
use draggy_voice::session::VoiceSession;
use draggy_voice::{download, manifest, native};

const WAIT: Duration = Duration::from_secs(60);
const ALONE: Situation = Situation {
    assistant_speaking: false,
    barge_in_enabled: true,
    push_to_talk: false,
};

fn models() -> PathBuf {
    PathBuf::from(std::env::var_os("DRAGGY_VOICE_MODELS").expect("DRAGGY_VOICE_MODELS is set"))
}

/// 24 kHz to 16 kHz: every three samples become two.
fn to_hearing_rate(pcm: &[i16]) -> Vec<f32> {
    let sample = |index: usize| f32::from(pcm[index]) / 32_768.0;
    (0..pcm.len() / 3)
        .flat_map(|group| {
            let first = group * 3;
            [sample(first), (sample(first + 1) + sample(first + 2)) / 2.0]
        })
        .collect()
}

#[tokio::test]
#[ignore = "downloads 628 MB"]
async fn a_download_the_pins_accept() {
    let root = models();
    let client = ReqwestClient::new().expect("client");
    let last = Mutex::new(None);
    download::download_all(&client, &root, &Cancel::new(), &|progress| {
        *last.lock().unwrap() = Some(progress);
    })
    .await
    .expect("download");
    assert!(manifest::missing_files(&root).is_empty());
    let last = last.into_inner().unwrap().expect("progress");
    assert_eq!(
        (last.loaded, last.files_done),
        (manifest::total_bytes(), manifest::FILES.len())
    );
}

#[test]
#[ignore = "needs the models"]
fn b_what_is_spoken_is_heard_and_can_be_interrupted() {
    let root = models();
    let begun = Instant::now();
    let engines = native::load(&root).expect("engines");
    println!("models loaded in {:?}", begun.elapsed());
    let (sender, events) = channel();
    let voices = manifest::installed_voices(&root);
    assert_eq!(voices.len(), 7);
    let sink = Arc::new(move |event| {
        let _ = sender.send(event);
    });
    let session = VoiceSession::start(engines, voices.clone(), manifest::DEFAULT_VOICE, sink)
        .expect("session");

    let sentence = "The quick brown fox jumps over the lazy dog.";
    for voice in &voices {
        let begun = Instant::now();
        let spoken = session.preview(voice, sentence, || true).expect("preview");
        let length_s = spoken.len() as f64 / 24_000.0;
        println!("{voice}: {length_s:.2} s of sound in {:?}", begun.elapsed());
        let mut heard = vec![0.0; 8_000];
        heard.extend(to_hearing_rate(&spoken));
        session.feed(&heard, ALONE);
        // The silence comes at its real pace, so the end-of-turn model answers before the cap does.
        for _ in 0..60 {
            session.feed(&[0.0; 512], ALONE);
            std::thread::sleep(Duration::from_millis(32));
        }
        let (text, took, ended) = loop {
            if let VoiceEvent::Utterance {
                text,
                transcribe_ms,
                turn_ms,
                ended,
                ..
            } = events.recv_timeout(WAIT).expect("utterance")
            {
                break (text, (transcribe_ms, turn_ms), ended);
            }
        };
        println!("  heard {text:?}, transcribe and turn ms {took:?}, ended {ended}");
        let words = |text: &str| -> String {
            text.to_lowercase()
                .chars()
                .filter(|letter| letter.is_alphabetic() || *letter == ' ')
                .collect()
        };
        assert_eq!(words(&text), words(sentence), "{voice}");
        session.reset_hearing();
        while events.try_recv().is_ok() {}
    }

    let begun = Instant::now();
    session.speak_start("t1", None, 1.0).expect("start");
    session.speak_push(
        "t1",
        "This is the first sentence. And this is a second one that goes on.",
    );
    loop {
        if let VoiceEvent::TtsFrames { pcm, .. } = events.recv_timeout(WAIT).expect("sound") {
            println!("first {} samples after {:?}", pcm.len(), begun.elapsed());
            break;
        }
    }
    let begun = Instant::now();
    let stopped = session.speak_stop("t1", Some(0.0), Some(true));
    println!("stopped in {:?}", begun.elapsed());
    assert_eq!(stopped.words_heard, 0);

    let begun = Instant::now();
    drop(session);
    println!("closed in {:?}", begun.elapsed());
}

#[test]
#[ignore = "needs the models"]
fn c_silence_and_noise_are_not_speech() {
    let root = models();
    let (sender, events) = channel();
    let sink = Arc::new(move |event| {
        let _ = sender.send(event);
    });
    let engines = native::load(&root).expect("engines");
    let voices = manifest::installed_voices(&root);
    let session =
        VoiceSession::start(engines, voices, manifest::DEFAULT_VOICE, sink).expect("session");
    let mut seed = 1_u32;
    let noise: Vec<f32> = (0..16_000 * 10)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed as f32 / u32::MAX as f32 - 0.5) * 0.05
        })
        .collect();
    session.feed(&vec![0.0; 16_000 * 5], ALONE);
    session.feed(&noise, ALONE);
    session.commit();
    assert!(events.recv_timeout(Duration::from_millis(300)).is_err());
}
