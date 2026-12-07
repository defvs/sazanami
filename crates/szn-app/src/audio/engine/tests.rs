//! The engine against tracks in memory, played into the null sink (faster than real time where the test allows).

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use crate::audio::output::NullOpts;
use crate::audio::testing::{Harness, MemSource, decoded, ended, id, noise_wav, same_samples, tone_wav};
use crate::audio::{Event, PlayState};

#[test]
fn plays_a_track_to_its_end_unchanged() {
    let src = MemSource::new();
    let file = noise_wav(44_100, 2.0, 1);
    src.add_held(&id('a'), file.clone());
    let mut h = Harness::start(src, 20.0, None);
    h.until(5.0, |s, _| !s.has_output && s.output_name.is_empty());
    h.engine.open(&id('a'));
    h.until(5.0, ended(1));
    h.wait(0.1);
    assert_eq!(h.states(), [PlayState::Stopped, PlayState::Buffering, PlayState::Playing, PlayState::Stopped]);
    assert_eq!(h.last.position, 0.0);
    assert!((h.last.duration - 2.0).abs() < 1e-9);
    assert_eq!(h.last.buffered, 1.0);
    let want = decoded(&file);
    let got = h.played();
    same_samples(&got, &want, 44_100);
    assert!(got.len() <= want.len(), "{} played of {}", got.len(), want.len());
}

#[test]
fn pauses_seeks_and_plays_on() {
    let src = MemSource::new();
    src.add_held(&id('a'), noise_wav(44_100, 4.0, 2));
    let mut h = Harness::start(src, 2.0, None);
    h.engine.open(&id('a'));
    h.until(5.0, |s, _| s.state == PlayState::Playing && s.position > 0.3);
    h.engine.pause();
    h.until(2.0, |s, _| s.state == PlayState::Paused);
    // The fade out takes a few more milliseconds; then the position stays.
    h.wait(0.4);
    let at = h.last.position;
    h.wait(0.6);
    assert_eq!(h.last.position, at, "the position moved while paused");
    h.engine.seek(3.0);
    h.until(2.0, |s, _| (s.position - 3.0).abs() < 1e-6);
    assert_eq!(h.last.state, PlayState::Paused);
    h.engine.play();
    h.until(2.0, |s, _| s.state == PlayState::Playing);
    h.until(3.0, ended(1));
    // Played on from 3 s: about a second of samples after the seek.
    let after_seek: Vec<f64> = h
        .events
        .iter()
        .filter_map(|e| match e {
            Event::Changed(s) if s.state == PlayState::Playing => Some(s.position),
            _ => None,
        })
        .collect();
    assert!(after_seek.last().is_some_and(|p| *p >= 3.0));
    // Seeking past the end ends the track.
    h.engine.play();
    h.until(2.0, |s, _| s.state == PlayState::Playing);
    h.engine.seek(99.0);
    h.until(3.0, ended(2));
}

#[test]
fn the_next_track_follows_without_a_gap() {
    let src = MemSource::new();
    let (a, b) = (noise_wav(44_100, 1.0, 3), noise_wav(44_100, 3.0, 4));
    src.add_held(&id('a'), a.clone());
    src.add_held(&id('b'), b.clone());
    let mut h = Harness::start(src, 10.0, None);
    h.engine.open(&id('a'));
    h.engine.preload(&id('b'));
    h.until(5.0, ended(1));
    // The queue opens the track that already plays: nothing changes.
    h.engine.open(&id('b'));
    h.until(2.0, |s, _| (s.duration - 3.0).abs() < 1e-9);
    assert_eq!(h.last.state, PlayState::Playing);
    h.until(5.0, ended(2));
    let mut want = decoded(&a);
    want.extend(decoded(&b));
    let got = h.played();
    same_samples(&got, &want, 44_100);
    assert!(got.len() <= want.len(), "{} played of {}", got.len(), want.len());
    assert_eq!(h.last.state, PlayState::Stopped);
}

#[test]
fn a_next_track_at_another_rate_follows_resampled() {
    let src = MemSource::new();
    src.add_held(&id('a'), tone_wav(44_100, 16, 2, 0.5, 441.0, 0.5));
    src.add_held(&id('b'), tone_wav(48_000, 24, 2, 0.5, 480.0, 0.5));
    let mut h = Harness::start(src, 2.0, None);
    h.engine.preload(&id('b'));
    h.engine.open(&id('a'));
    h.until(5.0, ended(2));
    let got = h.played();
    // Both at 44.1 kHz, one after the other.
    let frames = got.len() / 2;
    assert!((44_090..=44_102).contains(&frames), "{frames} frames");
    // No silence where one meets the other: the tone never stays near zero for long.
    let mut quiet = 0;
    for f in got[600..got.len() - 600].as_chunks::<2>().0 {
        quiet = if f[0].abs() < 0.01 { quiet + 1 } else { 0 };
        assert!(quiet < 4, "a gap of silence");
    }
}

#[test]
fn resamples_a_rate_the_output_does_not_take() {
    let src = MemSource::new();
    src.add_held(&id('a'), tone_wav(96_000, 24, 2, 1.0, 1000.0, 0.5));
    let mut h = Harness::start(src, 1.0, Some(48_000));
    h.engine.open(&id('a'));
    h.until(5.0, ended(1));
    let got = h.played();
    let frames = got.len() / 2;
    assert!((47_990..=48_002).contains(&frames), "{frames} frames");
    let mid = &got[9600..got.len() - 9600];
    let rms = (mid.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / mid.len() as f64).sqrt();
    assert!((rms - 0.5 / 2f64.sqrt()).abs() < 0.002, "rms {rms}");
}

#[test]
fn buffers_while_a_track_arrives_slowly() {
    let src = MemSource::new();
    let file = noise_wav(44_100, 3.0, 5);
    let speed = 4.0;
    // Far slower than it plays (so that it runs dry even on a slow machine), after half a second of nothing at all.
    src.add_arriving(&id('a'), file.clone(), 176_400.0 * speed * 0.3, 500);
    let mut h = Harness::start(src.clone(), speed, None);
    h.engine.open(&id('a'));
    h.until(10.0, ended(1));
    let states = h.states();
    let playing_at = states.iter().position(|s| *s == PlayState::Playing).unwrap();
    assert!(states[playing_at..].contains(&PlayState::Buffering), "{states:?}");
    let buffered: Vec<f64> = h
        .events
        .iter()
        .filter_map(|e| match e {
            Event::Changed(s) => Some(s.buffered),
            _ => None,
        })
        .collect();
    assert!(buffered.iter().any(|b| *b > 0.0 && *b < 1.0), "{buffered:?}");
    // The node's word that all of it is here may come a moment after the end.
    h.until(2.0, |s, _| s.buffered == 1.0);
    assert!(src.not_yet(&id('a')) > 0);
    // All of it played, once.
    let frames = h.played_without_gaps().len() / 2;
    assert!((132_250..=132_300).contains(&frames), "{frames} frames");
}

#[test]
fn seeks_beyond_what_has_arrived() {
    let src = MemSource::new();
    let speed = 4.0;
    // As fast as it plays.
    src.add_arriving(&id('a'), noise_wav(44_100, 6.0, 6), 176_400.0 * speed, 0);
    let mut h = Harness::start(src.clone(), speed, None);
    h.engine.open(&id('a'));
    h.until(5.0, |s, _| s.state == PlayState::Playing);
    let before = src.not_yet(&id('a'));
    h.engine.seek(5.0);
    h.until(2.0, |s, _| s.state == PlayState::Buffering && (s.position - 5.0).abs() < 1e-6);
    h.until(5.0, |s, _| s.state == PlayState::Playing);
    assert!(h.last.position >= 5.0);
    h.until(5.0, ended(1));
    assert!(src.not_yet(&id('a')) > before, "the node was not asked for bytes it did not have yet");
    // The position never went back before 5 s once there.
    let seen: Vec<f64> = h
        .events
        .iter()
        .filter_map(|e| match e {
            Event::Changed(s) if s.state != PlayState::Stopped => Some(s.position),
            _ => None,
        })
        .skip_while(|p| (*p - 5.0).abs() > 1e-6)
        .collect();
    assert!(seen.windows(2).all(|w| w[1] >= w[0]), "{seen:?}");
}

#[test]
fn a_track_that_fails_says_why() {
    let src = MemSource::new();
    src.add_failed(&id('c'), "No peer has this track.");
    let mut h = Harness::start(src, 1.0, None);
    h.engine.open(&id('c'));
    h.until(5.0, |_, ev| ev.iter().any(|e| matches!(e, Event::Failed(_))));
    assert!(h.events.contains(&Event::Failed("No peer has this track.".into())));
    assert_eq!(h.last.state, PlayState::Stopped);
    assert_eq!(h.last.error, "No peer has this track.");
    h.engine.open("not a track");
    h.until(2.0, |s, _| s.error == "This is not a track.");
}

#[test]
fn stop_forgets_the_track_and_volume_scales() {
    let src = MemSource::new();
    let file = noise_wav(44_100, 3.0, 7);
    src.add_held(&id('a'), file.clone());
    let mut h = Harness::start(src, 1.0, None);
    h.engine.set_volume(0.5);
    h.engine.open(&id('a'));
    h.until(5.0, |s, _| s.state == PlayState::Playing && s.position > 0.2);
    h.engine.stop();
    h.until(2.0, |s, _| s.state == PlayState::Stopped);
    assert_eq!((h.last.position, h.last.duration, h.last.buffered), (0.0, 0.0, 0.0));
    h.engine.play();
    h.wait(0.2);
    assert_eq!(h.last.state, PlayState::Stopped);
    let want = decoded(&file);
    let got = h.played();
    let skip = 1000;
    for i in skip..skip + 1000 {
        assert!((got[i] - want[i] * 0.125).abs() < 1e-7, "{} vs {}", got[i], want[i] * 0.125);
    }
}

#[test]
fn a_device_that_goes_away_gives_way_to_the_null_sink() {
    // 1: the device says it failed; 2: it stops asking for samples, without a word.
    for how in [1u8, 2] {
        let src = MemSource::new();
        src.add_held(&id('a'), noise_wav(44_100, 4.0, 10 + i32::from(how)));
        let gone = Arc::new(AtomicU8::new(0));
        let opts = NullOpts { speed: 2.0, fake_device: Some(gone.clone()), ..Default::default() };
        let mut h = Harness::start_with(src, opts);
        h.engine.open(&id('a'));
        h.until(5.0, |s, _| s.state == PlayState::Playing && s.position > 0.5 && s.has_output);
        assert_eq!(h.last.output_name, "Test device");
        gone.store(how, Ordering::Relaxed);
        h.until(5.0, |s, _| !s.has_output && s.output_name.is_empty());
        h.until(5.0, ended(1));
        assert!(h.events.iter().all(|e| !matches!(e, Event::Failed(_))));
        // It played on from where the device stopped: every frame once, the position never going back.
        let frames = h.played_without_gaps().len() / 2;
        assert!((176_390..=176_400).contains(&frames), "{how}: {frames} frames");
        let seen: Vec<f64> = h
            .events
            .iter()
            .filter_map(|e| match e {
                Event::Changed(s) if s.state != PlayState::Stopped => Some(s.position),
                _ => None,
            })
            .collect();
        assert!(seen.windows(2).all(|w| w[1] >= w[0]), "{how}: {seen:?}");
    }
}

/// The CPU time a minute of playback takes, into the null sink at real time (decoding, resampling, the engine's
/// thread, the sink's): `cargo test --release -p szn-app cpu_per_minute -- --ignored --nocapture`.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "plays two minutes at real time"]
fn cpu_per_minute() {
    use crate::audio::Engine;
    use crate::audio::output::{Choice, NullOpts};

    fn cpu_secs() -> f64 {
        let s = std::fs::read_to_string("/proc/self/stat").unwrap();
        let f: Vec<&str> = s[s.rfind(')').unwrap() + 2..].split(' ').collect();
        // utime and stime, in clock ticks (100 a second).
        (f[11].parse::<f64>().unwrap() + f[12].parse::<f64>().unwrap()) / 100.0
    }

    let cases = [
        ("44.1 kHz 16-bit stereo, at its rate", noise_wav(44_100, 62.0, 9), None),
        ("96 kHz 24-bit stereo, resampled to 48 kHz", tone_wav(96_000, 24, 2, 62.0, 1000.0, 0.5), Some(48_000)),
    ];
    for (name, file, rate) in cases {
        let src = MemSource::new();
        src.add_held(&id('a'), file);
        let (tx, rx) = std::sync::mpsc::channel();
        let choice = Choice::Null(NullOpts { rate, ..Default::default() });
        let engine = Engine::start(
            src,
            choice,
            Box::new(move |e| {
                let _ = tx.send(e);
            }),
        );
        engine.open(&id('a'));
        let mut pos = 0.0;
        while pos < 0.5 {
            if let Ok(Event::Changed(s)) = rx.recv() {
                pos = s.position;
            }
        }
        let (c0, t0, p0) = (cpu_secs(), std::time::Instant::now(), pos);
        while pos < p0 + 60.0 {
            if let Ok(Event::Changed(s)) = rx.recv() {
                pos = s.position;
            }
        }
        let cpu = (cpu_secs() - c0) * 60.0 / (pos - p0);
        let wall = t0.elapsed().as_secs_f64();
        println!("{name}: {cpu:.2} s of CPU per minute of playback ({:.2} % of a core; {wall:.1} s wall)", cpu / 0.6);
        drop(engine);
    }
}
