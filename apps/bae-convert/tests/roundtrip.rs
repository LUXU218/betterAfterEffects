//! End-to-end tests for `bae-convert`: bidirectional `.aep` ↔ `.bae` / `.baez`
//! / `.jsx` conversion, multi-version AE downgrade (26/25/24/23), `.baez`
//! embedded asset extraction, preflight inspection, strict/overwrite guards,
//! and batch directory discovery.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use bae_convert::cli::{self, Action};
use bae_convert::engine::{
    AeVersion, ConvertOptions, InputKind, TargetFormat, convert_batch, convert_one,
    discover_inputs, init_runtime, inspect_project,
};
use bae_interop_ae::aep;
use bae_model::{AssetFile, AuthorId, CommandRegistry, Project, Time};
use bae_package::{PackOptions, PackSource, WriteOptions};
use flate2::read::GzDecoder;
use serde_json::json;

fn fixture_aep_gz(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/bae-interop-ae/tests/aep")
        .join(name)
}

fn unpack_fixture(dir: &Path, gz_name: &str, out_name: &str) -> PathBuf {
    let gz_path = fixture_aep_gz(gz_name);
    let file = fs::File::open(&gz_path)
        .unwrap_or_else(|e| panic!("open fixture {}: {e}", gz_path.display()));
    let mut bytes = Vec::new();
    GzDecoder::new(file).read_to_end(&mut bytes).unwrap();
    let out = dir.join(out_name);
    fs::write(&out, &bytes).unwrap();
    out
}

fn minimal_png_bytes() -> Vec<u8> {
    // Valid 1x1 RGBA PNG.
    vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8,
        0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99, 0x3D, 0x1D, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ]
}

fn comp_and_layer_counts(aep_path: &Path) -> (usize, usize) {
    let bytes = fs::read(aep_path).unwrap();
    let doc = aep::read_aep(&bytes, "test.aep").unwrap();
    let comps = doc.root("comps").map_or(&[][..], |c| c.children.as_slice());
    let layers: usize = comps
        .iter()
        .map(|c| {
            c.children
                .iter()
                .find(|ch| ch.name == "layers")
                .map_or(0, |l| l.children.len())
        })
        .sum();
    (comps.len(), layers)
}

#[test]
fn aep_to_bae_to_aep_versions_roundtrip() {
    init_runtime();
    let dir = tempfile::tempdir().unwrap();
    let src_aep = unpack_fixture(dir.path(), "t1.aep.gz", "sample.aep");
    let expected_counts = comp_and_layer_counts(&src_aep);
    assert!(expected_counts.0 > 0);
    assert!(expected_counts.1 > 0);

    // 1. .aep -> .bae
    let bae_out = dir.path().join("sample.bae");
    let to_bae = convert_one(
        &src_aep,
        &ConvertOptions {
            target: Some(TargetFormat::Bae),
            output: Some(bae_out.clone()),
            ..ConvertOptions::default()
        },
    )
    .unwrap();
    assert_eq!(to_bae.input_kind, InputKind::AepProject);
    assert!(bae_out.is_file());

    // 2. .bae -> .aep for 26.x / 25.x / 24.x / 23.x / 22.x / 18.x (2021) / 17.x (2020)
    for (ver, expected_older) in [
        (AeVersion::V26, None),
        (AeVersion::V25, Some("25.6")),
        (AeVersion::V24, Some("24.6")),
        (AeVersion::V23, Some("23.6")),
        (AeVersion::V22, Some("22.6")),
        (AeVersion::V21, Some("18.2")),
        (AeVersion::V20, Some("17.7")),
    ] {
        let out_aep = dir.path().join(format!("back_{}.aep", ver.as_str()));
        let res = convert_one(
            &bae_out,
            &ConvertOptions {
                target: Some(TargetFormat::Aep(ver)),
                output: Some(out_aep.clone()),
                ..ConvertOptions::default()
            },
        )
        .unwrap();
        assert_eq!(res.output, out_aep);
        assert!(out_aep.is_file());

        let bytes = fs::read(&out_aep).unwrap();
        assert!(aep::is_aep(&bytes));
        assert_eq!(aep::older(&bytes).as_deref(), expected_older);
        assert_eq!(comp_and_layer_counts(&out_aep), expected_counts);
        // Legacy versions must also upgrade cleanly back via `aep::current`.
        if ver.legacy().is_some() {
            let upgraded = aep::current(&bytes).expect("legacy .aep must upgrade to AE 26");
            assert!(aep::read_aep(&upgraded, "upgraded.aep").is_ok());
        }
    }
}

#[test]
fn baez_embedded_assets_extracted_for_aep_and_jsx() {
    init_runtime();
    let dir = tempfile::tempdir().unwrap();
    let footage_dir = dir.path().join("orig_footage");
    fs::create_dir_all(&footage_dir).unwrap();
    let orig_png = footage_dir.join("hero.png");
    let png_bytes = minimal_png_bytes();
    fs::write(&orig_png, &png_bytes).unwrap();

    // Build a BAE project referencing `hero.png`, then pack into `.baez`.
    let mut project = Project::new();
    let mut reg = CommandRegistry::with_builtins();
    bae_motion::register_commands(&mut reg);
    let author = AuthorId::new("user:test").unwrap();

    let comp = reg
        .execute(
            &mut project.stage,
            &author,
            "comp.create",
            json!({
                "name": "Main",
                "width": 640,
                "height": 360,
                "fps": 30,
                "duration": Time::from_seconds(2.0)
            }),
        )
        .unwrap()
        .output["path"]
        .as_str()
        .unwrap()
        .to_owned();

    let asset_file = AssetFile::from_path(&orig_png, Some(dir.path()), false).unwrap();
    let assets_root = bae_model::PrimPath::new("/assets").unwrap();
    let asset_path = bae_model::PrimPath::new("/assets/hero_png").unwrap();
    project
        .stage
        .transact(&author, "Add PNG footage", |tx| {
            if tx.stage().prim(&assets_root).is_none() {
                tx.apply(bae_model::Op::CreatePrim {
                    path: assets_root.clone(),
                    specifier: bae_model::Specifier::Def,
                    prim_type: None,
                    index: None,
                })?;
            }
            tx.apply(bae_model::Op::CreatePrim {
                path: asset_path.clone(),
                specifier: bae_model::Specifier::Def,
                prim_type: Some(bae_model::PrimType::ASSET),
                index: None,
            })?;
            tx.apply(bae_model::Op::SetValue {
                path: asset_path.clone(),
                attr: "kind".into(),
                value: Some(bae_model::Value::String("footage".into())),
            })?;
            tx.apply(bae_model::Op::SetValue {
                path: asset_path.clone(),
                attr: "name".into(),
                value: Some(bae_model::Value::String("hero.png".into())),
            })?;
            tx.apply(bae_model::Op::SetValue {
                path: asset_path.clone(),
                attr: "width".into(),
                value: Some(bae_model::Value::Int(1)),
            })?;
            tx.apply(bae_model::Op::SetValue {
                path: asset_path.clone(),
                attr: "height".into(),
                value: Some(bae_model::Value::Int(1)),
            })?;
            bae_package::commands::write_asset_file(tx, &asset_path, &asset_file)?;
            Ok::<_, bae_model::CommandError>(())
        })
        .unwrap();

    reg.execute(
        &mut project.stage,
        &author,
        "layer.create",
        json!({
            "comp": comp,
            "kind": "footage",
            "source": "/assets/hero_png"
        }),
    )
    .unwrap();

    let src_bae = dir.path().join("packed_src.bae");
    project.save_as(&src_bae).unwrap();
    let baez = dir.path().join("handoff.baez");
    let pack_report = bae_package::pack(
        &PackSource::project(&project),
        &baez,
        &PackOptions::default(),
        WriteOptions::default(),
    )
    .unwrap();
    assert_eq!(pack_report.stats.files, 1);

    // Delete original footage completely to simulate another machine.
    fs::remove_dir_all(&footage_dir).unwrap();
    assert!(!orig_png.exists());

    // Convert `.baez` -> `.aep` into a brand-new folder.
    let export_dir = dir.path().join("ae_delivery");
    let out_aep = export_dir.join("handoff.aep");
    let res = convert_one(
        &baez,
        &ConvertOptions {
            target: Some(TargetFormat::Aep(AeVersion::V26)),
            output: Some(out_aep.clone()),
            extract_assets: true,
            ..ConvertOptions::default()
        },
    )
    .unwrap();
    assert_eq!(res.extracted_assets, 1);
    let assets_dir = res.extracted_assets_dir.as_ref().expect("assets dir");
    let extracted_png = assets_dir.join("hero.png");
    assert!(extracted_png.is_file(), "extracted PNG must exist on disk");
    assert_eq!(fs::read(&extracted_png).unwrap(), png_bytes);

    // Read the generated `.aep` back and verify the footage path points to the extracted PNG.
    let aep_bytes = fs::read(&out_aep).unwrap();
    let doc = aep::read_aep(&aep_bytes, "handoff.aep").unwrap();
    let assets = doc.root("assets").expect("assets group");
    let found_file = assets
        .children
        .iter()
        .filter_map(|a| a.spec.attrs.get("file:original")?.value.as_ref()?.as_str())
        .next()
        .expect("footage file:original in .aep");
    assert!(
        Path::new(found_file).is_file(),
        "AEP footage path must exist on disk: {found_file}"
    );
    assert!(
        found_file.to_ascii_lowercase().ends_with("hero.png"),
        "unexpected extracted path: {found_file}"
    );

    // Also export `.baez` -> `.jsx` (CC 2018–2026 rebuild script).
    let out_jsx = export_dir.join("handoff.jsx");
    let jsx_res = convert_one(
        &baez,
        &ConvertOptions {
            target: Some(TargetFormat::Jsx),
            output: Some(out_jsx.clone()),
            extract_assets: true,
            write_report: true,
            ..ConvertOptions::default()
        },
    )
    .unwrap();
    let script = fs::read_to_string(&out_jsx).unwrap();
    assert!(script.starts_with("#target aftereffects"));
    assert!(script.is_ascii());
    assert!(script.contains("BAE_IMPORT_DATA"));
    assert!(jsx_res.report_file.as_ref().is_some_and(|p| p.is_file()));
}

#[test]
fn inspect_detects_older_ae_downgrade_losses_and_strict_mode() {
    init_runtime();
    let dir = tempfile::tempdir().unwrap();
    let meshes_aep = unpack_fixture(dir.path(), "meshes.aep.gz", "meshes.aep");

    let bae_path = dir.path().join("meshes.bae");
    convert_one(
        &meshes_aep,
        &ConvertOptions {
            target: Some(TargetFormat::Bae),
            output: Some(bae_path.clone()),
            ..ConvertOptions::default()
        },
    )
    .unwrap();

    let report_26 = inspect_project(&bae_path, AeVersion::V26).unwrap();
    assert!(report_26.can_write_cleanly, "{:?}", report_26);

    let report_23 = inspect_project(&bae_path, AeVersion::V23).unwrap();
    assert!(
        !report_23.older_version_losses.is_empty(),
        "AE 23 inspection must flag AE 26 3D mesh layers"
    );
    assert!(!report_23.can_write_cleanly);

    // Strict mode refuses downgrading meshes to 23.x.
    let strict_out = dir.path().join("meshes_strict_23.aep");
    let strict_err = convert_one(
        &bae_path,
        &ConvertOptions {
            target: Some(TargetFormat::Aep(AeVersion::V23)),
            output: Some(strict_out.clone()),
            strict: true,
            ..ConvertOptions::default()
        },
    );
    assert!(strict_err.is_err());
    assert!(!strict_out.exists());

    // Default lenient mode writes a valid 23.x `.aep` with warnings.
    let lenient_out = dir.path().join("meshes_lenient_23.aep");
    let lenient_ok = convert_one(
        &bae_path,
        &ConvertOptions {
            target: Some(TargetFormat::Aep(AeVersion::V23)),
            output: Some(lenient_out.clone()),
            strict: false,
            ..ConvertOptions::default()
        },
    )
    .unwrap();
    assert!(lenient_out.is_file());
    assert!(!lenient_ok.warnings.is_empty());

    // Overwrite guard blocks clobbering without `--overwrite`.
    let blocked = convert_one(
        &bae_path,
        &ConvertOptions {
            target: Some(TargetFormat::Aep(AeVersion::V23)),
            output: Some(lenient_out.clone()),
            overwrite: false,
            ..ConvertOptions::default()
        },
    );
    assert!(blocked.is_err());

    // Overwrite succeeds when enabled.
    let overwritten = convert_one(
        &bae_path,
        &ConvertOptions {
            target: Some(TargetFormat::Aep(AeVersion::V23)),
            output: Some(lenient_out.clone()),
            overwrite: true,
            ..ConvertOptions::default()
        },
    );
    assert!(overwritten.is_ok());
}

#[test]
fn batch_directory_discovery_and_cli_dispatch() {
    init_runtime();
    let dir = tempfile::tempdir().unwrap();
    let inbox = dir.path().join("inbox");
    let nested = inbox.join("sub");
    fs::create_dir_all(&nested).unwrap();

    // 1. Single-file `.bae`
    let mut p1 = Project::new();
    let bae_file = inbox.join("alpha.bae");
    p1.save_as(&bae_file).unwrap();

    // 2. Legacy `.bae/` folder
    let mut p2 = Project::new();
    let bae_dir = inbox.join("beta.bae");
    p2.save_as_folder(&bae_dir).unwrap();

    // 3. `.aep` in nested directory
    let aep_file = unpack_fixture(&nested, "t1.aep.gz", "gamma.aep");
    assert!(aep_file.is_file());

    let found = discover_inputs(std::slice::from_ref(&inbox)).unwrap();
    assert_eq!(found.len(), 3, "found: {found:?}");

    let out_dir = dir.path().join("batch_aep");
    fs::create_dir_all(&out_dir).unwrap();
    let results = convert_batch(
        &found,
        &ConvertOptions {
            target: Some(TargetFormat::Aep(AeVersion::V25)),
            output: Some(out_dir.clone()),
            ..ConvertOptions::default()
        },
        |_, _, _| {},
    );
    assert_eq!(results.len(), 3);
    for (input, res) in results {
        let ok = res.unwrap_or_else(|e| panic!("failed {}: {e:#}", input.display()));
        assert!(ok.output.is_file());
        assert!(ok.output.starts_with(&out_dir));
    }

    // CLI dispatch test: `inspect --json` and `convert --to jsx`.
    let action = cli::dispatch([
        "bae-convert",
        "inspect",
        bae_file.to_str().unwrap(),
        "--ae",
        "24",
        "--json",
    ])
    .unwrap();
    assert!(matches!(action, Action::Cli(code) if code == std::process::ExitCode::SUCCESS));

    let cli_jsx = dir.path().join("cli_out.jsx");
    let action = cli::dispatch([
        "bae-convert",
        "convert",
        bae_file.to_str().unwrap(),
        "--to",
        "jsx",
        "-o",
        cli_jsx.to_str().unwrap(),
    ])
    .unwrap();
    assert!(matches!(action, Action::Cli(code) if code == std::process::ExitCode::SUCCESS));
    assert!(cli_jsx.is_file());
}
