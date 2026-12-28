//! Scratch: what evenly spaced movies give with the decoder component, and how fast.
use bae_media::{FrameRequest, MediaFormats, OpenOptions};
use std::hash::{Hash as _, Hasher as _};
use std::path::Path;

fn only() -> MediaFormats {
    bae_media::component::install().unwrap();
    assert!(bae_media::component::installed());
    let all = MediaFormats::builtin();
    MediaFormats::from_formats(all.iter().filter(|format| format.id() == "ffmpeg").cloned())
}

#[test]
fn even_movies() {
    let formats = only();
    let mut names = Vec::new();
    for folder in [Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"), std::env::var_os("BAE_EVEN").unwrap().into()] {
        names.extend(std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().path()));
    }
    names.retain(|p| p.extension().is_some_and(|e| ["mp4", "mov", "mkv", "ts", "webm", "avi"].iter().any(|x| e == *x)));
    names.sort();
    for path in names {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let mut source = match formats.open(&path, &OpenOptions::default()) {
            Ok(source) => source,
            Err(e) => {
                println!("EVEN {name}: {e}");
                continue;
            }
        };
        let info = source.info().clone();
        let video = info.video.unwrap();
        let count = video.frame_count.unwrap() as i64;
        let mut ways = Vec::new();
        let on: Vec<i64> = (0..count).collect();
        let jumps: Vec<i64> = (0..60).map(|i| i * 7919 % count).collect();
        for asked in [on, jumps] {
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            let mut errors = 0;
            for index in asked {
                match source.decode_cpu(&FrameRequest::new(index)) {
                    Ok(frame) => frame.data.hash(&mut hash),
                    Err(_) => errors += 1,
                }
            }
            ways.push((hash.finish(), errors));
        }
        println!("EVEN {name}: {} {count} at {:?}: {ways:x?}", info.format, video.frame_rate);
    }
}

#[test]
fn how_fast() {
    let Some(path) = std::env::var_os("BAE_FAST") else { return };
    let mut source = only().open(Path::new(&path), &OpenOptions::default()).unwrap();
    let count = source.info().video.as_ref().unwrap().frame_count.unwrap() as i64;
    for _ in 0..3 {
        let began = std::time::Instant::now();
        for index in 0..count {
            source.decode_cpu(&FrameRequest::new(index)).unwrap();
        }
        let on = began.elapsed().as_secs_f64() * 1e3 / count as f64;
        let began = std::time::Instant::now();
        for i in 0..20 {
            source.decode_cpu(&FrameRequest::new(i * 7919 % count)).unwrap();
        }
        println!("FAST {on:.2} ms a frame in order, {:.0} ms a jump", began.elapsed().as_secs_f64() * 1e3 / 20.0);
    }
}
