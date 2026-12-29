//! Command-line interface for `bae-convert`.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, bail};
use clap::{Arg, ArgAction, ArgMatches, Command};
use serde_json::json;

use crate::engine::{
    self, AeVersion, ConvertOptions, TargetFormat, convert_batch, discover_inputs, inspect_project,
};

/// Parsed startup action from process arguments.
pub enum Action {
    Gui(Vec<PathBuf>),
    Cli(ExitCode),
}

fn build_cli() -> Command {
    Command::new("bae-convert")
        .version(env!("CARGO_PKG_VERSION"))
        .about("BAE (.bae/.baez) 与 After Effects (.aep/.jsx/.mogrt) 双向工程转换工具")
        .long_about(
            "BAE 与 After Effects 双向工程转换工具。\n\
             无参数启动时自动打开图形界面（支持拖拽文件与文件夹批量转换）；\n\
             也可通过子命令在命令行中批量预检与转换。\n\n\
             常用示例：\n\
             \x20 bae-convert                                     启动图形界面\n\
             \x20 bae-convert convert Film.bae                    转为 AE 2026 (.aep)\n\
             \x20 bae-convert convert Film.baez --ae 22           转为 AE 2022 (.aep) 并自动解包素材\n\
             \x20 bae-convert convert Film.bae --ae 20            转为 AE 2020 (.aep)\n\
             \x20 bae-convert convert Film.bae --to jsx           导出全版本 AE 脚本 (CC 2018–2026)\n\
             \x20 bae-convert convert Legacy.aep --to bae         将 AE 工程转为 BAE 单文件\n\
             \x20 bae-convert inspect Film.bae --ae 22            转换前兼容性预检",
        )
        .subcommand(
            Command::new("gui")
                .about("启动桌面图形界面（可附带预加载的工程文件或目录）")
                .arg(
                    Arg::new("inputs")
                        .value_name("PATH")
                        .num_args(0..)
                        .value_parser(clap::value_parser!(PathBuf))
                        .help("启动后自动加入队列的工程文件或目录"),
                ),
        )
        .subcommand(
            Command::new("convert")
                .about("转换一个或多个工程文件/目录（支持 BAE ↔ AEP/JSX/BAEZ/JSON）")
                .arg(
                    Arg::new("inputs")
                        .value_name("INPUT")
                        .required(true)
                        .num_args(1..)
                        .value_parser(clap::value_parser!(PathBuf))
                        .help("源工程文件或包含工程的目录（支持 .bae / .baez / .aep / .mogrt / .bae-interchange.json）"),
                )
                .arg(
                    Arg::new("to")
                        .long("to")
                        .short('t')
                        .value_name("FORMAT")
                        .value_parser(["aep", "jsx", "interchange", "json", "bae", "baez"])
                        .help("目标格式：aep / jsx / interchange / bae / baez（缺省时 BAE→aep，AE→bae）"),
                )
                .arg(
                    Arg::new("ae")
                        .long("ae")
                        .alias("for")
                        .value_name("VERSION")
                        .default_value("26.x")
                        .value_parser([
                            "26", "26.x", "2026", "25", "25.x", "2025", "24", "24.x", "2024",
                            "23", "23.x", "2023", "22", "22.x", "2022", "21", "21.x", "2021",
                            "18", "18.x", "20", "20.x", "2020", "17", "17.x",
                        ])
                        .help("导出 .aep 时的目标 AE 版本：26/25/24/23/22/21(18.x)/20(17.x)"),
                )
                .arg(
                    Arg::new("out")
                        .long("out")
                        .short('o')
                        .value_name("PATH")
                        .value_parser(clap::value_parser!(PathBuf))
                        .help("输出文件路径（单文件）或输出目录（批量转换）"),
                )
                .arg(
                    Arg::new("overwrite")
                        .long("overwrite")
                        .short('f')
                        .action(ArgAction::SetTrue)
                        .help("允许覆盖已存在的输出文件"),
                )
                .arg(
                    Arg::new("strict")
                        .long("strict")
                        .action(ArgAction::SetTrue)
                        .help("严格模式：遇到目标版本不支持的特性时中止，不自动跳过"),
                )
                .arg(
                    Arg::new("no-extract-assets")
                        .long("no-extract-assets")
                        .action(ArgAction::SetTrue)
                        .help("转换 .baez 为 AE 格式时，不自动解包内嵌素材与字体到旁边"),
                )
                .arg(
                    Arg::new("used-only")
                        .long("used-only")
                        .action(ArgAction::SetTrue)
                        .help("输出 .baez 时仅打包合成实际使用到的素材"),
                )
                .arg(
                    Arg::new("embed-fonts")
                        .long("embed-fonts")
                        .action(ArgAction::SetTrue)
                        .help("输出 .baez 时同时打包已授权的字体文件"),
                )
                .arg(
                    Arg::new("write-report")
                        .long("write-report")
                        .action(ArgAction::SetTrue)
                        .help("在输出文件旁生成 .convert-report.txt 转换报告"),
                )
                .arg(
                    Arg::new("json")
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .help("以 JSON 格式输出转换结果"),
                ),
        )
        .subcommand(
            Command::new("inspect")
                .about("只读预检工程结构、素材状态与转回指定 AE 版本的兼容性")
                .arg(
                    Arg::new("inputs")
                        .value_name("INPUT")
                        .required(true)
                        .num_args(1..)
                        .value_parser(clap::value_parser!(PathBuf))
                        .help("要预检的工程文件或目录"),
                )
                .arg(
                    Arg::new("ae")
                        .long("ae")
                        .alias("for")
                        .value_name("VERSION")
                        .default_value("26.x")
                        .value_parser([
                            "26", "26.x", "2026", "25", "25.x", "2025", "24", "24.x", "2024",
                            "23", "23.x", "2023", "22", "22.x", "2022", "21", "21.x", "2021",
                            "18", "18.x", "20", "20.x", "2020", "17", "17.x",
                        ])
                        .help("评估转回该 AE 版本时的兼容性（26/25/24/23/22/21(18.x)/20(17.x)）"),
                )
                .arg(
                    Arg::new("json")
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .help("以 JSON 格式输出预检结果"),
                ),
        )
}

/// Dispatch CLI arguments. Returns [`Action::Gui`] when the user starts without
/// arguments or runs `bae-convert gui`.
pub fn dispatch<I, T>(args: I) -> anyhow::Result<Action>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let raw: Vec<OsString> = args.into_iter().map(Into::into).collect();
    // Launching with no arguments opens the GUI directly.
    if raw.len() <= 1 {
        return Ok(Action::Gui(Vec::new()));
    }

    // Convenience: `bae-convert path/to/file.bae ...` without typing `convert`
    // is routed as `bae-convert convert ...`, unless it starts with a flag or
    // known subcommand.
    let first = raw[1].to_string_lossy();
    let is_known = matches!(
        first.as_ref(),
        "gui" | "convert" | "inspect" | "help" | "-h" | "--help" | "-V" | "--version"
    );
    let normalized = if !is_known && !first.starts_with('-') {
        let mut v = Vec::with_capacity(raw.len() + 1);
        v.push(raw[0].clone());
        v.push(OsString::from("convert"));
        v.extend_from_slice(&raw[1..]);
        v
    } else {
        raw
    };

    let matches = build_cli().get_matches_from(normalized);
    match matches.subcommand() {
        None => Ok(Action::Gui(Vec::new())),
        Some(("gui", sub)) => {
            let paths = sub
                .get_many::<PathBuf>("inputs")
                .map(|vals| vals.cloned().collect())
                .unwrap_or_default();
            Ok(Action::Gui(paths))
        }
        Some(("convert", sub)) => Ok(Action::Cli(run_convert(sub)?)),
        Some(("inspect", sub)) => Ok(Action::Cli(run_inspect(sub)?)),
        Some((other, _)) => bail!("未知子命令：{other}"),
    }
}

fn parse_target(sub: &ArgMatches) -> anyhow::Result<Option<TargetFormat>> {
    let ae_ver = sub
        .get_one::<String>("ae")
        .and_then(|s| AeVersion::parse(s))
        .unwrap_or(AeVersion::V26);
    let explicitly_set_ae = sub.value_source("ae") == Some(clap::parser::ValueSource::CommandLine);
    match sub.get_one::<String>("to").map(String::as_str) {
        Some("aep") => Ok(Some(TargetFormat::Aep(ae_ver))),
        Some("jsx") => Ok(Some(TargetFormat::Jsx)),
        Some("interchange") | Some("json") => Ok(Some(TargetFormat::Interchange)),
        Some("bae") => Ok(Some(TargetFormat::Bae)),
        Some("baez") => Ok(Some(TargetFormat::Baez)),
        Some(other) => bail!("不支持的目标格式：{other}"),
        None if explicitly_set_ae => Ok(Some(TargetFormat::Aep(ae_ver))),
        None => Ok(None),
    }
}

fn run_convert(sub: &ArgMatches) -> anyhow::Result<ExitCode> {
    engine::init_runtime();
    let raw_inputs: Vec<PathBuf> = sub
        .get_many::<PathBuf>("inputs")
        .context("缺少输入路径")?
        .cloned()
        .collect();
    let inputs = discover_inputs(&raw_inputs)?;
    if inputs.is_empty() {
        bail!("未在指定路径中找到可转换的工程文件。");
    }

    let options = ConvertOptions {
        target: parse_target(sub)?,
        output: sub.get_one::<PathBuf>("out").cloned(),
        overwrite: sub.get_flag("overwrite"),
        strict: sub.get_flag("strict"),
        extract_assets: !sub.get_flag("no-extract-assets"),
        used_only: sub.get_flag("used-only"),
        embed_fonts: sub.get_flag("embed-fonts"),
        write_report: sub.get_flag("write-report"),
    };
    let as_json = sub.get_flag("json");

    let results = convert_batch(&inputs, &options, |done, total, path| {
        if !as_json && total > 1 {
            eprintln!("[{done}/{total}] 已处理：{}", path.display());
        }
    });

    let mut failed = 0usize;
    let mut json_items = Vec::new();
    for (idx, (input, res)) in results.into_iter().enumerate() {
        match res {
            Ok(ok) => {
                if as_json {
                    json_items.push(json!({ "ok": true, "result": ok }));
                } else {
                    if idx > 0 {
                        println!("\n{}", "─".repeat(60));
                    }
                    println!("{}", ok.format_zh());
                }
            }
            Err(err) => {
                failed += 1;
                if as_json {
                    json_items.push(json!({
                        "ok": false,
                        "input": input,
                        "error": format!("{err:#}"),
                    }));
                } else {
                    if idx > 0 {
                        eprintln!("\n{}", "─".repeat(60));
                    }
                    eprintln!("转换失败 [{}]：\n{err:#}", input.display());
                }
            }
        }
    }

    if as_json {
        println!("{}", serde_json::to_string_pretty(&json_items)?);
    }

    if failed > 0 {
        Ok(ExitCode::FAILURE)
    } else {
        Ok(ExitCode::SUCCESS)
    }
}

fn run_inspect(sub: &ArgMatches) -> anyhow::Result<ExitCode> {
    engine::init_runtime();
    let raw_inputs: Vec<PathBuf> = sub
        .get_many::<PathBuf>("inputs")
        .context("缺少输入路径")?
        .cloned()
        .collect();
    let inputs = discover_inputs(&raw_inputs)?;
    if inputs.is_empty() {
        bail!("未在指定路径中找到可预检的工程文件。");
    }
    let ae_ver = sub
        .get_one::<String>("ae")
        .and_then(|s| AeVersion::parse(s))
        .unwrap_or(AeVersion::V26);
    let as_json = sub.get_flag("json");

    let mut failed = 0usize;
    let mut json_items = Vec::new();
    for (idx, input) in inputs.iter().enumerate() {
        match inspect_project(input, ae_ver) {
            Ok(report) => {
                if as_json {
                    json_items.push(json!({ "ok": true, "report": report }));
                } else {
                    if idx > 0 {
                        println!("\n{}", "─".repeat(60));
                    }
                    println!("{}", report.format_zh());
                }
            }
            Err(err) => {
                failed += 1;
                if as_json {
                    json_items.push(json!({
                        "ok": false,
                        "input": input,
                        "error": format!("{err:#}"),
                    }));
                } else {
                    eprintln!("预检失败 [{}]：\n{err:#}", input.display());
                }
            }
        }
    }

    if as_json {
        println!("{}", serde_json::to_string_pretty(&json_items)?);
    }

    if failed > 0 {
        Ok(ExitCode::FAILURE)
    } else {
        Ok(ExitCode::SUCCESS)
    }
}
