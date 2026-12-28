//! Scratch: which frame a picture of the tests' grey movies (160 x 96, frame n is 20 + 9 n) is of,
//! after the decoder and on the card. What is wrong goes to the file `BAE_GREYS`.
use std::io::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

static LOOKED: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

pub fn say(text: &str) {
    if let Some(path) = std::env::var_os("BAE_GREYS") {
        let file = std::fs::File::options()
            .append(true)
            .create(true)
            .open(path);
        let _ = file.and_then(|mut file| {
            file.write_all(format!("{} {text}\n", std::process::id()).as_bytes())
        });
    }
}

fn ours(path: &Path) -> bool {
    static ON: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| std::env::var_os("BAE_GREYS").is_some());
    let name = path.file_name().and_then(|name| name.to_str());
    *ON && matches!(name, Some("known.mp4" | "copy.mp4"))
}

fn frame_of(grey: f64) -> i64 {
    ((grey - 20.0) / 9.0).round() as i64
}

fn count(which: usize) {
    let n = LOOKED[which].fetch_add(1, Ordering::Relaxed) + 1;
    if n % 100 == 0 {
        say(&format!(
            "looked at {n} {}",
            ["decoded", "on the card"][which]
        ));
    }
}

pub fn decoded(
    path: &Path,
    index: i64,
    seek: Option<i64>,
    trail: &[i64],
    luma: impl FnOnce() -> Option<u8>,
) {
    if !ours(path) {
        return;
    }
    let Some(luma) = luma() else { return };
    count(0);
    let is = frame_of((f64::from(luma) - 16.0) * 255.0 / 219.0);
    if is != index || trail.last() != Some(&index) {
        say(&format!(
            "DECODER asked {index}, is {is} (luma {luma}), seek {seek:?}, samples {trail:?}, {}",
            path.display()
        ));
    }
}

pub fn on_the_card(
    path: &Path,
    index: i64,
    gpu: &crate::gpu::MediaGpu,
    texture: &bae_gpu::wgpu::Texture,
) {
    if !ours(path) || texture.width() != 160 {
        return;
    }
    let (texture, context, path) = (texture.clone(), gpu.context().clone(), path.to_owned());
    // (Beside it: the picture does not change any more, and nobody waits for this.)
    std::thread::spawn(move || {
        let Ok(image) = bae_gpu::transfer::read_texture(&context, &texture) else {
            return;
        };
        count(1);
        let pixel = image.pixel(80, 48);
        let value = half::f16::from_le_bytes([pixel[0], pixel[1]]).to_f64();
        let is = frame_of(value * 255.0);
        if is != index {
            say(&format!(
                "CARD asked {index}, is {is} ({value}), {}",
                path.display()
            ));
        }
    });
}
