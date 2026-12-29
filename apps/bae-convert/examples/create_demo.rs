//! Generate a rich multi-layer BAE sample project (`.bae` + `.baez`) containing
//! a solid background, animated PNG footage, animated shape layer with keyframes
//! and expression, and a bilingual Chinese/English title text layer.
//!
//! Usage:
//!   cargo run -p bae-convert --example create_demo -- <OUT_DIR>

use std::env;
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use bae_convert::engine::init_runtime;
use bae_model::{
    AssetFile, AuthorId, CommandRegistry, Ease, Expression, Interpolation, Keyframe, Op, PrimPath,
    PrimType, Project, Specifier, Time, Value,
};
use bae_package::{PackOptions, PackSource, WriteOptions};
use serde_json::json;

fn write_gradient_png(path: &Path, width: u32, height: u32) -> anyhow::Result<()> {
    let file = File::create(path)?;
    let w = BufWriter::new(file);
    let mut encoder = png::Encoder::new(w, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    let mut data = vec![0u8; (width * height * 4) as usize];
    for y in 0..height {
        for x in 0..width {
            let idx = ((y * width + x) * 4) as usize;
            let border = x < 6 || y < 6 || x >= width - 6 || y >= height - 6;
            if border {
                data[idx] = 240;
                data[idx + 1] = 245;
                data[idx + 2] = 255;
                data[idx + 3] = 255;
            } else {
                let fx = x as f32 / width as f32;
                let fy = y as f32 / height as f32;
                data[idx] = (40.0 + fx * 180.0) as u8;
                data[idx + 1] = (110.0 + fy * 110.0) as u8;
                data[idx + 2] = (230.0 - fx * 90.0) as u8;
                data[idx + 3] = 255;
            }
        }
    }
    writer.write_image_data(&data)?;
    Ok(())
}

fn main() -> anyhow::Result<()> {
    init_runtime();
    let out_dir = env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("target/ae-convert-test"));
    let footage_dir = out_dir.join("source_footage");
    fs::create_dir_all(&footage_dir)?;

    let card_png = footage_dir.join("gradient_card.png");
    write_gradient_png(&card_png, 480, 240)?;

    let mut project = Project::new();
    let mut reg = CommandRegistry::with_builtins();
    bae_motion::register_commands(&mut reg);
    let author = AuthorId::new("user:demo").unwrap();

    // 1. Main composition: 1920x1080, 30 fps, 5s.
    let comp_out = reg.execute(
        &mut project.stage,
        &author,
        "comp.create",
        json!({
            "name": "MainComp",
            "width": 1920,
            "height": 1080,
            "fps": 30,
            "duration": Time::from_seconds(5.0),
            "background": [0.07, 0.09, 0.14, 1.0]
        }),
    )?;
    let comp = comp_out.output["path"].as_str().unwrap().to_owned();

    // 2. Background solid layer.
    reg.execute(
        &mut project.stage,
        &author,
        "layer.create",
        json!({
            "comp": comp,
            "kind": "solid",
            "name": "BG_Solid",
            "size": [1920, 1080],
            "color": [0.08, 0.11, 0.18, 1.0]
        }),
    )?;

    // 3. PNG footage asset + animated footage layer.
    let asset_file = AssetFile::from_path(&card_png, Some(&out_dir), false)?;
    let assets_root = PrimPath::new("/assets")?;
    let asset_path = PrimPath::new("/assets/gradient_card")?;
    project.stage.transact(&author, "Import demo PNG", |tx| {
        if tx.stage().prim(&assets_root).is_none() {
            tx.apply(Op::CreatePrim {
                path: assets_root.clone(),
                specifier: Specifier::Def,
                prim_type: None,
                index: None,
            })?;
        }
        tx.apply(Op::CreatePrim {
            path: asset_path.clone(),
            specifier: Specifier::Def,
            prim_type: Some(PrimType::ASSET),
            index: None,
        })?;
        tx.apply(Op::SetValue {
            path: asset_path.clone(),
            attr: "kind".into(),
            value: Some(Value::String("footage".into())),
        })?;
        tx.apply(Op::SetValue {
            path: asset_path.clone(),
            attr: "name".into(),
            value: Some(Value::String("gradient_card.png".into())),
        })?;
        tx.apply(Op::SetValue {
            path: asset_path.clone(),
            attr: "width".into(),
            value: Some(Value::Int(480)),
        })?;
        tx.apply(Op::SetValue {
            path: asset_path.clone(),
            attr: "height".into(),
            value: Some(Value::Int(240)),
        })?;
        bae_package::commands::write_asset_file(tx, &asset_path, &asset_file)?;
        Ok::<_, bae_model::CommandError>(())
    })?;

    let card_layer = reg.execute(
        &mut project.stage,
        &author,
        "layer.create",
        json!({
            "comp": comp,
            "kind": "footage",
            "name": "Card_PNG",
            "source": "/assets/gradient_card"
        }),
    )?;
    let card_path = PrimPath::new(card_layer.output["path"].as_str().unwrap())?;

    // 4. Animated shape layer (rectangle with rotation keyframes + expression).
    let shape_layer = reg.execute(
        &mut project.stage,
        &author,
        "layer.create",
        json!({
            "comp": comp,
            "kind": "shape",
            "name": "Spinning_Rect",
            "color": [0.18, 0.78, 0.92, 1.0],
            "shape": "rect"
        }),
    )?;
    let shape_path = PrimPath::new(shape_layer.output["path"].as_str().unwrap())?;

    // 5. Bilingual title text layer.
    let text_layer = reg.execute(
        &mut project.stage,
        &author,
        "layer.create",
        json!({
            "comp": comp,
            "kind": "text",
            "name": "Title_ZH",
            "text": "BAE 转 AEP 实测 / Hello AE",
            "font_size": 84.0,
            "color": [0.96, 0.98, 1.0, 1.0]
        }),
    )?;
    let text_path = PrimPath::new(text_layer.output["path"].as_str().unwrap())?;

    // Add eased keyframes and an expression across layers.
    let easy = vec![Ease {
        speed: 0.0,
        influence: 66.67,
    }];
    let key = |value: Value| {
        let mut kf = Keyframe::linear(value);
        kf.interp_in = Interpolation::Bezier;
        kf.interp_out = Interpolation::Bezier;
        kf.ease_in = easy.clone();
        kf.ease_out = easy.clone();
        kf
    };

    project
        .stage
        .transact(&author, "Animate demo layers", |tx| {
            // Card_PNG slides in from left and settles at (560, 620).
            tx.apply(Op::SetKeyframe {
                path: card_path.clone(),
                attr: "transform:position".into(),
                time: Time::from_seconds(0.0),
                keyframe: key(Value::Vec3([260.0, 620.0, 0.0])),
            })?;
            tx.apply(Op::SetKeyframe {
                path: card_path.clone(),
                attr: "transform:position".into(),
                time: Time::from_seconds(1.5),
                keyframe: key(Value::Vec3([620.0, 620.0, 0.0])),
            })?;
            tx.apply(Op::SetValue {
                path: card_path.clone(),
                attr: "transform:scale".into(),
                value: Some(Value::Vec3([115.0, 115.0, 100.0])),
            })?;

            // Spinning_Rect moves to right side and rotates 0 -> 360 deg + sine Y wave expression.
            tx.apply(Op::SetValue {
                path: shape_path.clone(),
                attr: "transform:position".into(),
                value: Some(Value::Vec3([1320.0, 620.0, 0.0])),
            })?;
            tx.apply(Op::SetExpression {
                path: shape_path.clone(),
                attr: "transform:position".into(),
                expression: Some(Expression::new(
                    "[value[0], value[1] + Math.sin(time * 3) * 40]",
                )),
            })?;
            tx.apply(Op::SetKeyframe {
                path: shape_path.clone(),
                attr: "transform:rotation".into(),
                time: Time::from_seconds(0.0),
                keyframe: key(Value::Float(0.0)),
            })?;
            tx.apply(Op::SetKeyframe {
                path: shape_path.clone(),
                attr: "transform:rotation".into(),
                time: Time::from_seconds(3.0),
                keyframe: key(Value::Float(360.0)),
            })?;

            // Title_ZH fades in and glides into top center.
            tx.apply(Op::SetKeyframe {
                path: text_path.clone(),
                attr: "transform:position".into(),
                time: Time::from_seconds(0.0),
                keyframe: key(Value::Vec3([430.0, 340.0, 0.0])),
            })?;
            tx.apply(Op::SetKeyframe {
                path: text_path.clone(),
                attr: "transform:position".into(),
                time: Time::from_seconds(1.0),
                keyframe: key(Value::Vec3([430.0, 270.0, 0.0])),
            })?;
            tx.apply(Op::SetKeyframe {
                path: text_path.clone(),
                attr: "transform:opacity".into(),
                time: Time::from_seconds(0.0),
                keyframe: key(Value::Float(0.0)),
            })?;
            tx.apply(Op::SetKeyframe {
                path: text_path.clone(),
                attr: "transform:opacity".into(),
                time: Time::from_seconds(1.0),
                keyframe: key(Value::Float(100.0)),
            })?;
            Ok::<_, bae_model::CommandError>(())
        })?;

    let bae_path = out_dir.join("bae_demo.bae");
    project.save_as(&bae_path)?;

    let baez_path = out_dir.join("bae_demo.baez");
    bae_package::pack(
        &PackSource::project(&project),
        &baez_path,
        &PackOptions::default(),
        WriteOptions { overwrite: true },
    )?;

    println!("CREATED_BAE: {}", bae_path.display());
    println!("CREATED_BAEZ: {}", baez_path.display());
    Ok(())
}
