//! Pictures of the panel (tmp branch only).
use crate::panel::Page;
use crate::tests::{App, click, open_with, until};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;

fn shot(h: &mut Harness<'static, App>, name: &str) {
    until(h, "pictures", |h| h.state().service.all_pictures());
    for _ in 0..4 {
        h.step();
    }
    let image = h.render().unwrap();
    let out = std::path::PathBuf::from(std::env::var("PICTURES").unwrap());
    std::fs::create_dir_all(&out).unwrap();
    let file = std::fs::File::create(out.join(format!("{name}.png"))).unwrap();
    let mut png = png::Encoder::new(file, image.width(), image.height());
    png.set_color(png::ColorType::Rgba);
    png.set_depth(png::BitDepth::Eight);
    png.write_header()
        .unwrap()
        .write_image_data(image.as_raw())
        .unwrap();
}

#[test]
fn pictures() {
    let root = tempfile::tempdir().unwrap();
    crate::words::ZH.iter().for_each(|_| ());
    bae_market::register_words();
    bae_ui::i18n::register(crate::words::ZH);
    bae_ui::i18n::register(&[
        ("Stylize", "风格化"),
        ("Color Correction", "颜色校正"),
        ("Generate", "生成"),
        ("Text", "文字"),
        ("Cancel", "取消"),
        ("Search", "搜索"),
        ("Transition", "过渡"),
        ("OK", "确定"),
    ]);
    let zh = std::env::var("PICTURES_LANG").as_deref() != Ok("en");
    bae_ui::i18n::set_lang(if zh {
        bae_ui::Lang::Zh
    } else {
        bae_ui::Lang::En
    });
    let mut names: Vec<String> =
        std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins/market"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
    names.sort();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut h = open_with(root.path(), &names, [1060.0, 720.0], 2.0);
    until(&mut h, "the catalog", |h| {
        h.state().service.state().catalog.is_some()
    });
    shot(&mut h, "1-found");
    for id in [
        "halftone",
        "crt-screen",
        "duotone",
        "lower-thirds",
        "entrances",
    ] {
        h.state().service.install(&format!("org.bae.{id}"));
    }
    until(&mut h, "installed", |h| {
        h.state().store().all().len() == 5 && h.state().service.state().jobs.is_empty()
    });
    h.state().service.enable("org.bae.duotone", false);
    until(&mut h, "disabled", |h| {
        !h.state().store().get("org.bae.duotone").unwrap().enabled
    });
    shot(&mut h, "2-found-installed");
    h.state_mut().panel.open("org.bae.honeycomb");
    shot(&mut h, "3-details");
    h.state_mut().panel.page = Page::Found(Some("workflow"));
    h.step();
    h.state().service.install("org.bae.stagger");
    until(&mut h, "asked", |h| {
        h.state().service.state().asked.is_some()
    });
    shot(&mut h, "4-ask");
    h.state().service.answer(false);
    h.state_mut().panel.open("org.bae.stagger");
    shot(&mut h, "5-script-details");
    // One of them older than the market's.
    let home = h.state().dirs.user_plugins.join("org.bae.crt-screen");
    std::fs::rename(home.join("1.0.0"), home.join("0.9.0")).unwrap();
    for file in ["installed.json", "0.9.0/bae-plugin.toml"] {
        let text = std::fs::read_to_string(home.join(file)).unwrap();
        std::fs::write(home.join(file), text.replacen("1.0.0", "0.9.0", 1)).unwrap();
    }
    h.state().service.look();
    until(&mut h, "an update", |h| {
        h.state().service.state().updates.len() == 1
    });
    h.state_mut().panel.page = Page::Installed;
    shot(&mut h, "6-installed");
    let _ = (click, h.query_by_label(""));
}
