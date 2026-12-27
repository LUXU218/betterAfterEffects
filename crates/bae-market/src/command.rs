//! `bae plugin`: with what the host has (`check`, `list`), finding, installing, updating,
//! removing and packing.
//!
//! With `--json` every answer is one object with a `status`. It ends with 0 when it did what it
//! was asked, 2 when the package is at fault, 3 when somebody has to approve, 1 otherwise.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use bae_app::{AppBuilder, AppModule, Registry};
use bae_i18n::tr;
use bae_platform::AppDirs;
use bae_platform::cli::{CliSubcommand, SubcommandContext};
use bae_plugin::PluginManifest;
use bae_plugin::locale::Locale;
use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use serde_json::{Value, json};

use crate::catalog::{Catalog, Listing};
use crate::github::Address;
use crate::{Ask, Done, Installed, Level, Market, Origin, Problem, Source, Staged, Store};

/// Somebody has to approve first.
const APPROVE: u8 = 3;
const PACKAGE: u8 = 2;

/// Puts `install`, `remove` and the others beside what `bae plugin` has already. After
/// `bae_plugin::PluginModule`.
#[derive(Debug, Default)]
pub struct MarketModule;

impl AppModule for MarketModule {
    fn name(&self) -> &str {
        "bae-market"
    }

    fn build(&self, app: &mut AppBuilder) {
        crate::register_words();
        let plugin = CliSubcommand::new("plugin", "Install, remove, check and list plugins")
            .with_args(|cmd| arguments(bae_plugin::module::args(cmd)))
            .uses_plugins_for(bae_plugin::module::needs_plugins)
            .with_run(run);
        let registry: std::sync::Arc<Registry<CliSubcommand>> = app.registry();
        let owner = app.current_owner();
        if let Err(error) = registry.replace(owner, "plugin", std::sync::Arc::new(plugin)) {
            tracing::warn!("plugin subcommand not registered: {error}");
        }
    }
}

fn arguments(cmd: Command) -> Command {
    let json = || {
        Arg::new("json")
            .long("json")
            .action(ArgAction::SetTrue)
            .help("Print machine-readable JSON")
    };
    let package = |help: &'static str| {
        Arg::new("package")
            .value_name("PACKAGE")
            .required(true)
            .value_parser(value_parser!(PathBuf))
            .help(help)
    };
    let id = || {
        Arg::new("id")
            .value_name("ID")
            .required(true)
            .num_args(1..)
            .help("Plugin ids, as `bae plugin list` has them")
    };
    cmd.subcommand(
        Command::new("install")
            .about("Install a plugin from the market, a file, a folder or a repository on GitHub")
            .arg(package(
                "An id in the market, a .baeplugin file, a folder with bae-plugin.toml, or \
                 owner/repository[@version] on GitHub (the address of its page, too)",
            ))
            .arg(
                Arg::new("approve")
                    .long("approve")
                    .value_name("APPROVAL")
                    .help("Approve what the plugin asks for: the code the first try printed"),
            )
            .arg(json()),
    )
    .subcommand(
        Command::new("search")
            .about("Find plugins in the market")
            .arg(
                Arg::new("words")
                    .value_name("WORDS")
                    .num_args(0..)
                    .help("What it is about; everything there is without any"),
            )
            .arg(
                Arg::new("category")
                    .long("category")
                    .value_name("CATEGORY")
                    .value_parser(clap::builder::PossibleValuesParser::new(
                        bae_plugin::manifest::MARKET_CATEGORIES,
                    )),
            )
            .arg(json()),
    )
    .subcommand(
        Command::new("update")
            .about("Update plugins, each from where it was installed from")
            .arg(
                Arg::new("id")
                    .value_name("ID")
                    .num_args(0..)
                    .help("Only these; all of them without any"),
            )
            .arg(
                Arg::new("check")
                    .long("check")
                    .action(ArgAction::SetTrue)
                    .help("Only say what there is"),
            )
            .arg(json()),
    )
    .subcommand(
        Command::new("remove")
            .visible_alias("uninstall")
            .about("Remove installed plugins (projects keep what they have of them)")
            .arg(id())
            .arg(json()),
    )
    .subcommand(
        Command::new("rollback")
            .about("Go back to the version an update took the place of")
            .arg(id())
            .arg(json()),
    )
    .subcommand(
        Command::new("enable")
            .about("Load plugins again that were disabled")
            .arg(id())
            .arg(json()),
    )
    .subcommand(
        Command::new("disable")
            .about("Keep plugins installed without loading them")
            .arg(id())
            .arg(json()),
    )
    .subcommand(
        Command::new("info")
            .about("Show what a package contains and what it asks for")
            .arg(package(
                "As for `install`, or the id of an installed plugin",
            ))
            .arg(json()),
    )
    .subcommand(
        Command::new("release-entry")
            .about("List a .baeplugin file in the folder of the plugin market")
            .arg(package("The .baeplugin file, as it can be downloaded"))
            .arg(
                Arg::new("market")
                    .long("market")
                    .value_name("DIR")
                    .default_value("market")
                    .value_parser(value_parser!(PathBuf))
                    .help("The folder `market` of BAE's repository"),
            )
            .arg(
                Arg::new("url")
                    .long("url")
                    .value_name("URL")
                    .help("Where it can be downloaded; without it, it is copied into the folder"),
            )
            .arg(
                Arg::new("no-follow")
                    .long("no-follow")
                    .action(ArgAction::SetTrue)
                    .help(
                        "Do not have the market take later releases of that repository by itself",
                    ),
            )
            .arg(json()),
    )
    .subcommand(
        Command::new("pack")
            .about("Check a plugin folder and write it as one .baeplugin file")
            .arg(package("The folder with bae-plugin.toml"))
            .arg(
                Arg::new("out")
                    .long("out")
                    .short('o')
                    .value_name("PATH")
                    .value_parser(value_parser!(PathBuf))
                    .help("The file, or the folder it goes into (default: this one)"),
            )
            .arg(json()),
    )
}

/// What a command has to say: to people, and to programs.
struct Answer {
    text: String,
    json: Value,
    code: ExitCode,
}

impl Answer {
    fn new(text: impl Into<String>, json: Value) -> Self {
        Self {
            text: text.into(),
            json,
            code: ExitCode::SUCCESS,
        }
    }
}

fn run(ctx: &mut SubcommandContext<'_>) -> anyhow::Result<ExitCode> {
    let Some((name, matches)) = ctx.matches.subcommand() else {
        return Ok(ExitCode::from(PACKAGE));
    };
    if ["check", "list", "runner"].contains(&name) {
        return bae_plugin::module::run(ctx);
    }
    let dirs = ctx.app.resource::<AppDirs>();
    let dirs = dirs.ok_or_else(|| anyhow::anyhow!("no folders to install into"))?;
    let market = Market::new(dirs, Source::bae());
    let store = &market.store;
    let done = match name {
        "install" => install(&market, matches),
        "search" => search(&market, matches),
        "update" => update(&market, matches),
        "remove" => each(matches, |id| remove(store, id)),
        "rollback" => each(matches, |id| rollback(store, id)),
        "enable" => each(matches, |id| enable(store, dirs, id, true)),
        "disable" => each(matches, |id| enable(store, dirs, id, false)),
        "info" => info(&market, matches),
        "pack" => pack(store, matches),
        "release-entry" => release_entry(store, matches),
        other => anyhow::bail!("unknown subcommand {other}"),
    };
    let answer = done.unwrap_or_else(|problem| failed(&problem));
    if matches.get_flag("json") {
        println!("{}", serde_json::to_string_pretty(&answer.json)?);
    } else if answer.code == ExitCode::SUCCESS {
        println!("{}", answer.text);
    } else {
        eprintln!("{}", answer.text);
    }
    Ok(answer.code)
}

fn failed(problem: &Problem) -> Answer {
    let mut json = json!({
        "status": "error",
        "code": problem.code(),
        "message": problem.sentence(),
    });
    let mut text = problem.sentence();
    if let Problem::Invalid(all) | Problem::Loops(all) = problem {
        let all: Vec<String> = all.iter().map(ToString::to_string).collect();
        for more in &all[1.min(all.len())..] {
            text += &format!("\n  {more}");
        }
        json["problems"] = json!(all);
    }
    Answer {
        text,
        json,
        code: ExitCode::from(if problem.of_the_package() { PACKAGE } else { 1 }),
    }
}

fn path(matches: &ArgMatches) -> &Path {
    matches.get_one::<PathBuf>("package").expect("required")
}

/// The id, if it is none of a file's or folder's.
fn as_id(path: &Path) -> Option<&str> {
    let id = path.to_str().filter(|_| !path.exists())?;
    bae_plugin::id::check_plugin_id(id).ok().map(|()| id)
}

/// The catalog as it is now, or as it was if nobody answers.
fn catalog(market: &Market) -> Result<Catalog, Problem> {
    let catalog = match market.look() {
        Err(problem @ (Problem::Fetching(_) | Problem::NoCatalog)) => match market.known() {
            Some(known) => {
                eprintln!("{} {}", problem.sentence(), old(&known));
                known
            }
            None => return Err(problem),
        },
        done => done?,
    };
    for (stopped, why) in market.withdraw(&catalog)? {
        let text = tr("{name} was withdrawn and is not loaded any more: {why}");
        let text = text.replace("{name}", &name(&stopped.manifest, &stopped.locale));
        eprintln!("{}", text.replace("{why}", why.why.get()));
    }
    Ok(catalog)
}

fn old(catalog: &Catalog) -> String {
    tr("This is the list of {date}.").replace("{date}", &catalog.published)
}

/// The catalog, if there is one: a repository can be installed from without it.
fn any_catalog(market: &Market) -> Option<Catalog> {
    catalog(market)
        .inspect_err(|problem| eprintln!("{}", problem.sentence()))
        .ok()
}

/// Nobody ends it but the user, with the whole program.
fn never() -> std::sync::atomic::AtomicBool {
    std::sync::atomic::AtomicBool::new(false)
}

/// Fetches the newest version of `listing`.
fn fetch(market: &Market, listing: &Listing) -> Result<Staged, Problem> {
    let release = (listing.newest()).ok_or_else(|| Problem::NotInCatalog(listing.id.clone()))?;
    market.fetch(listing, release, &never(), &|_| {})
}

/// What `from` names, unpacked, where it is from, and how to name exactly that again: an id in
/// the market, a file or a folder, a repository.
fn stage(market: &Market, from: &Path) -> Result<(Staged, Origin, String), Problem> {
    if let Some(id) = as_id(from) {
        let catalog = catalog(market)?;
        let listing = catalog.get(id);
        let listing = listing.ok_or_else(|| Problem::NotInCatalog(id.to_owned()))?;
        return Ok((fetch(market, listing)?, market.origin(), id.to_owned()));
    }
    let address = match from.to_str().filter(|_| !from.exists()) {
        Some(text) => Address::parse(text)?,
        None => None,
    };
    let Some(address) = address else {
        return Ok((market.store.stage(from)?, Origin::File, quoted(from)));
    };
    let found = market.find(&address)?;
    let catalog = any_catalog(market);
    let staged = market.fetch_found(&found, catalog.as_ref(), &never(), &|_| {})?;
    Ok((staged, found.origin(), found.address().to_string()))
}

fn install(market: &Market, matches: &ArgMatches) -> Result<Answer, Problem> {
    let (staged, origin, again) = stage(market, path(matches))?;
    let approval = matches.get_one::<String>("approve").map(String::as_str);
    let (text, json) = match put(market, staged, origin, approval)? {
        Put::Done { text, json } => (format!("{text}\n{}", tr(LATER)), json),
        Put::Ask { about, ask } => {
            let again = format!("bae plugin install {again} --approve {}", ask.approval);
            return Ok(approve(&about, &ask, &again));
        }
    };
    Ok(Answer::new(text, json))
}

/// Whose it is, when nobody looked at it: `From owner/name on GitHub. We did not check it.`
fn unchecked(staged: &Staged) -> Option<String> {
    let from = staged.repository()?.to_string();
    let text = tr("It is {repository}'s, from GitHub. Nobody at BAE has looked at it.");
    Some(text.replace("{repository}", &from))
}

enum Put {
    Done { text: String, json: Value },
    Ask { about: String, ask: Box<Ask> },
}

fn put(
    market: &Market,
    staged: Staged,
    origin: Origin,
    approval: Option<&str>,
) -> Result<Put, Problem> {
    let (id, version) = (staged.id().to_owned(), staged.package.version().to_string());
    let name = name(staged.manifest(), &staged.package.locale);
    let mut about = summary(staged.manifest(), &staged.package.locale);
    let unchecked = unchecked(&staged);
    if let Some(whose) = &unchecked {
        about += &format!("\n{whose}");
    }
    let from = origin.clone();
    let done = match market.store.install(staged, origin, approval) {
        Err(Problem::Approval(ask)) => return Ok(Put::Ask { about, ask }),
        done => done?,
    };
    let say = |text: &str| {
        tr(text)
            .replace("{name}", &name)
            .replace("{version}", &version)
    };
    let (status, text, before) = match &done {
        Done::Installed => ("installed", say("{name} {version} is installed."), None),
        Done::AlreadyThere => (
            "unchanged",
            say("{name} {version} was installed already."),
            None,
        ),
        Done::Instead(before) => (
            "updated",
            say("{name} is {version} now, it was {before}.")
                .replace("{before}", &before.to_string()),
            Some(before.to_string()),
        ),
    };
    let text = [Some(text), unchecked].into_iter().flatten();
    Ok(Put::Done {
        text: text.collect::<Vec<_>>().join("\n"),
        json: json!({"status": status, "id": id, "version": version, "before": before, "origin": from}),
    })
}

fn search(market: &Market, matches: &ArgMatches) -> Result<Answer, Problem> {
    let catalog = catalog(market)?;
    let words: Vec<&str> = (matches.get_many::<String>("words").into_iter().flatten())
        .map(String::as_str)
        .collect();
    let category = matches.get_one::<String>("category").map(String::as_str);
    let found = catalog.search(&words.join(" "), category);
    let (mut text, mut json) = (Vec::new(), Vec::new());
    for listing in &found {
        let newest = listing.newest().expect("only those are found");
        let installed = market.store.get(&listing.id).ok();
        let here = installed.as_ref().map(|i| i.record.version.to_string());
        text.push(format!(
            "{}  {} {}{}\n    {}",
            listing.id,
            listing.name.get(),
            newest.version,
            match &here {
                Some(here) => tr(" (installed: {version})").replace("{version}", here),
                None => String::new(),
            },
            listing.summary.get(),
        ));
        json.push(json!({
            "id": listing.id,
            "kind": listing.kind,
            "name": listing.name,
            "summary": listing.summary,
            "author": listing.author.name,
            "license": listing.license,
            "category": listing.category,
            "version": newest.version.to_string(),
            "level": newest.level,
            "permissions": newest.permissions,
            "size": newest.package.size,
            "installed": here,
        }));
    }
    if text.is_empty() {
        text.push(tr("Nothing was found.").to_owned());
    }
    Ok(Answer::new(
        text.join("\n"),
        json!({"status": "found", "catalog": catalog.published, "plugins": json}),
    ))
}

fn update(market: &Market, matches: &ArgMatches) -> Result<Answer, Problem> {
    let ids: Vec<&String> = (matches.get_many("id").into_iter().flatten()).collect();
    for id in &ids {
        market.store.get(id)?;
    }
    let wanted = |id: &str| ids.is_empty() || ids.iter().any(|i| *i == id);
    // (Whoever has only what came from repositories needs no catalog.)
    let catalog = match catalog(market) {
        Err(problem)
            if market
                .store
                .all()
                .iter()
                .any(|i| i.record.origin == market.origin()) =>
        {
            return Err(problem);
        }
        catalog => catalog.ok(),
    };
    let (mut text, mut json) = (Vec::new(), Vec::new());
    let mut code = ExitCode::SUCCESS;
    let failed = |text: &mut Vec<String>, json: &mut Vec<Value>, id: &str, problem: &Problem| {
        text.push(format!("{id}: {}", problem.sentence()));
        json.push(json!({
            "status": "error", "id": id, "code": problem.code(), "message": problem.sentence(),
        }));
        ExitCode::from(1)
    };
    let mut updates = catalog
        .as_ref()
        .map_or_else(Vec::new, |c| market.updates(c));
    // One that cannot be asked holds up nobody else.
    for (installed, update) in market.follow(catalog.as_ref()) {
        match update {
            Ok(update) => updates.push(update),
            Err(problem) if wanted(installed.id()) => {
                code = failed(&mut text, &mut json, installed.id(), &problem);
            }
            Err(_) => {}
        }
    }
    for update in updates {
        let id = update.installed.id();
        if !wanted(id) {
            continue;
        }
        // (What may draw otherwise is for whoever asks for it by its name.)
        let waits = update.is_major() && ids.is_empty();
        if matches.get_flag("check") || waits {
            let name = name(&update.installed.manifest, &update.installed.locale);
            let line = tr(match update.is_major() {
                true => {
                    "{name}: {version} is there, installed is {before}. Pictures may look different with it. To have it: bae plugin update {id}"
                }
                false => "{name}: {version} is there, installed is {before}.",
            });
            let line = line.replace("{name}", &name).replace("{id}", id);
            let line = line.replace("{version}", &update.version.to_string());
            text.push(line.replace("{before}", &update.installed.record.version.to_string()));
            json.push(json!({
                "status": "available",
                "major": update.is_major(),
                "id": id,
                "version": update.version.to_string(),
                "before": update.installed.record.version.to_string(),
                "changes": update.changes,
            }));
            continue;
        }
        let approval = update.installed.record.approval.as_deref();
        let fetched = market.fetch_update(&update, catalog.as_ref(), &never(), &|_| {});
        let done = fetched.and_then(|(staged, origin)| put(market, staged, origin, approval));
        let done = match done {
            Ok(done) => done,
            Err(problem) => {
                code = failed(&mut text, &mut json, id, &problem);
                continue;
            }
        };
        match done {
            Put::Done {
                text: line,
                json: one,
            } => {
                text.push(line);
                json.push(one);
            }
            // (The old one is used until then.)
            Put::Ask { about, ask } => {
                let from = match &update.from {
                    crate::UpdateFrom::Market(_) => id.to_owned(),
                    crate::UpdateFrom::GitHub(found) => found.address().to_string(),
                };
                let again = format!("bae plugin install {from} --approve {}", ask.approval);
                let asked = approve(&about, &ask, &again);
                text.push(asked.text);
                let mut one = asked.json;
                one["id"] = json!(id);
                json.push(one);
                code = asked.code;
            }
        }
    }
    if text.is_empty() {
        text.push(tr("Everything is up to date.").to_owned());
    }
    Ok(Answer {
        text: text.join("\n"),
        json: json!({"status": "done", "plugins": json}),
        code,
    })
}

const LATER: &str = "BAE loads it when it starts. One that is open finds it with Preferences > Plug-in & Script Folders > Search Again.";

fn quoted(path: &Path) -> String {
    let path = path.display().to_string();
    match path.contains(' ') {
        true => format!("\"{path}\""),
        false => path,
    }
}

/// What it asks for, and how to say yes.
fn approve(about: &str, ask: &Ask, again: &str) -> Answer {
    let mut text = format!("{about}\n{}\n", tr(asks(ask.level)));
    for grant in &ask.grants {
        let mark = if grant.serious { '!' } else { '-' };
        text += &format!("  {mark} {}\n", grant.sentence());
    }
    text += &format!("{}\n  {again}", tr("To install it, approve that:"));
    Answer {
        text,
        json: json!({
            "status": "approval_required",
            "level": ask.level,
            "asks": grants(ask),
            "approval": ask.approval,
        }),
        code: ExitCode::from(APPROVE),
    }
}

/// How what it asks for begins.
fn asks(level: Level) -> &'static str {
    match level {
        Level::Native => {
            "It is a program of its own and can do everything you can. It says that it will:"
        }
        _ => "It carries a script, which could:",
    }
}

fn grants(ask: &Ask) -> Value {
    let one = |g: &crate::Grant| json!({"key": g.key, "text": g.sentence(), "serious": g.serious});
    ask.grants.iter().map(one).collect()
}

/// Does `what` with every id. The first problem is the answer; what was done before stays so.
fn each(
    matches: &ArgMatches,
    what: impl Fn(&str) -> Result<(String, Value), Problem>,
) -> Result<Answer, Problem> {
    let ids = matches.get_many::<String>("id").into_iter().flatten();
    let (mut text, mut json) = (Vec::new(), Vec::new());
    for id in ids {
        let (line, value) = what(id)?;
        text.push(line);
        json.push(value);
    }
    Ok(Answer::new(
        text.join("\n"),
        json!({"status": "done", "plugins": json}),
    ))
}

fn remove(store: &Store, id: &str) -> Result<(String, Value), Problem> {
    let gone = store.remove(id)?;
    let text = tr("{name} is removed. Projects that use it keep what they have of it.");
    Ok((
        text.replace("{name}", &name(&gone.manifest, &gone.locale)),
        json!({"id": id, "version": gone.record.version.to_string()}),
    ))
}

fn rollback(store: &Store, id: &str) -> Result<(String, Value), Problem> {
    let there = store.go_back(id)?;
    let (now, before) = (&there.record.version, there.record.before.as_ref());
    let before = before.map(|b| b.version.to_string()).unwrap_or_default();
    let text = tr(match &there.record.unwanted {
        Some(_) => "{name} is {version} again. {before} does not come by itself any more.",
        None => "{name} is {version} again.",
    });
    let text = text.replace("{name}", &name(&there.manifest, &there.locale));
    Ok((
        (text.replace("{version}", &now.to_string())).replace("{before}", &before),
        json!({"id": id, "version": now.to_string(), "before": before}),
    ))
}

fn enable(store: &Store, dirs: &AppDirs, id: &str, on: bool) -> Result<(String, Value), Problem> {
    let there = bae_plugin::PluginHost::scan(&bae_plugin::plugin_dirs(dirs)).candidates;
    if !there.iter().any(|c| c.manifest.plugin.id == id) {
        return Err(Problem::NotInstalled(id.to_owned()));
    }
    let changed = store.enable(id, on)?;
    let text = match on {
        true => "{id} is loaded again from the next start on.",
        false => "{id} stays installed and is not loaded from the next start on.",
    };
    Ok((
        tr(text).replace("{id}", id),
        json!({"id": id, "enabled": on, "changed": changed}),
    ))
}

fn pack(store: &Store, matches: &ArgMatches) -> Result<Answer, Problem> {
    let staged = store.stage(path(matches))?;
    let out = matches.get_one::<PathBuf>("out").cloned();
    let packed = crate::pack(&staged, &out.unwrap_or_else(|| PathBuf::from(".")))?;
    Ok(Answer::new(
        format!(
            "{}\n  size   {}\n  sha256 {}\n{}\n{}",
            packed.file.display(),
            packed.size,
            packed.sha256,
            packed.note.display(),
            tr(
                "Put both files into the release: people install from the repository by the small one."
            )
        ),
        json!({
            "status": "packed",
            "id": staged.id(),
            "version": staged.package.version().to_string(),
            "file": packed.file,
            "note": packed.note,
            "size": packed.size,
            "sha256": packed.sha256,
        }),
    ))
}

fn release_entry(store: &Store, matches: &ArgMatches) -> Result<Answer, Problem> {
    let package = path(matches);
    let staged = store.stage(package)?;
    let market = matches.get_one::<PathBuf>("market").expect("has a default");
    let url = matches.get_one::<String>("url").map(String::as_str);
    let follow = !matches.get_flag("no-follow");
    let entry = crate::enter(
        &staged,
        package,
        url,
        follow,
        market,
        &bae_platform::today(),
    )?;
    let text = tr("{name} {version} is listed in {file}")
        .replace("{name}", entry.listing.name.get())
        .replace("{version}", &staged.package.version().to_string())
        .replace("{file}", &entry.file.display().to_string());
    Ok(Answer::new(
        text,
        json!({"status": "listed", "file": entry.file, "entry": entry.listing}),
    ))
}

/// The name in the user's language.
fn name(manifest: &PluginManifest, locale: &Locale) -> String {
    let zh = (bae_i18n::lang() == bae_i18n::Lang::Zh).then(|| locale.get(&["plugin", "name"]));
    zh.flatten().unwrap_or(&manifest.plugin.name).to_owned()
}

/// `Vignette 1.0.0, com.example.vignette`, what it is and by whom.
fn summary(manifest: &PluginManifest, locale: &Locale) -> String {
    let p = &manifest.plugin;
    let mut text = format!("{} {} ({})", name(manifest, locale), p.version, p.id);
    let zh =
        (bae_i18n::lang() == bae_i18n::Lang::Zh).then(|| locale.get(&["plugin", "description"]));
    let description = zh.flatten().unwrap_or(&p.description);
    if !description.is_empty() {
        text += &format!("\n{description}");
    }
    if !p.authors.is_empty() {
        text += &format!("\n{} {}", tr("By"), p.authors.join(", "));
    }
    text
}

fn contents(manifest: &PluginManifest) -> Value {
    let files = |list: &[bae_plugin::manifest::FileDecl]| -> Value {
        list.iter().map(|f| f.name.as_str()).collect()
    };
    json!({
        "effects": manifest.effects.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
        "presets": files(&manifest.presets),
        "templates": files(&manifest.templates),
        "commands": manifest.commands.iter().map(|c| c.name.as_str())
            .chain(manifest.automations.iter().map(|a| a.name.as_str())).collect::<Vec<_>>(),
    })
}

fn info(market: &Market, matches: &ArgMatches) -> Result<Answer, Problem> {
    let from = path(matches);
    match as_id(from).map(|id| market.store.get(id)) {
        Some(Ok(installed)) => Ok(info_installed(&installed)),
        None | Some(Err(Problem::NotInstalled(_))) => Ok(info_package(&stage(market, from)?.0)),
        Some(Err(problem)) => Err(problem),
    }
}

fn describe(manifest: &PluginManifest, locale: &Locale) -> (String, Value) {
    let p = &manifest.plugin;
    let mut text = summary(manifest, locale);
    let inside = contents(manifest);
    for (what, names) in inside.as_object().into_iter().flatten() {
        let names: Vec<&str> = (names.as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .collect();
        if !names.is_empty() {
            text += &format!("\n  {what}: {}", names.join(", "));
        }
    }
    let json = json!({
        "id": p.id,
        "version": p.version.to_string(),
        "name": p.name,
        "name_zh": locale.get(&["plugin", "name"]),
        "description": p.description,
        "description_zh": locale.get(&["plugin", "description"]),
        "authors": p.authors,
        "license": p.license,
        "homepage": p.homepage,
        "level": Level::of(manifest),
        "contents": inside,
        "effect_ids": (manifest.effects.iter()).map(|e| manifest.effect_full_id(e)).collect::<Vec<_>>(),
        "template_files": manifest.templates.iter().map(|t| t.file.as_str()).collect::<Vec<_>>(),
        "preset_files": manifest.presets.iter().map(|p| p.file.as_str()).collect::<Vec<_>>(),
    });
    (text, json)
}

fn info_installed(installed: &Installed) -> Answer {
    let (mut text, mut json) = describe(&installed.manifest, &installed.locale);
    let changed = installed.changed();
    if !installed.enabled {
        text += &format!("\n{}", tr("It is disabled."));
    }
    if changed {
        text += &format!("\n{}", tr("Its files were changed after it was installed."));
    }
    json["installed"] = json!({
        "path": installed.path,
        "enabled": installed.enabled,
        "changed": changed,
        "fingerprint": installed.record.fingerprint,
        "origin": installed.record.origin,
    });
    json["status"] = json!("installed");
    Answer::new(text, json)
}

fn info_package(staged: &Staged) -> Answer {
    let (mut text, mut json) = describe(staged.manifest(), &staged.package.locale);
    if let Some(whose) = unchecked(staged) {
        text += &format!("\n{whose}");
        json["repository"] = json!(staged.repository());
    }
    match staged.ask() {
        Some(ask) => {
            text += &format!("\n{}", tr(asks(ask.level)));
            for grant in &ask.grants {
                text += &format!("\n  - {}", grant.sentence());
            }
            json["asks"] = grants(&ask);
            json["approval"] = json!(ask.approval);
        }
        None => text += &format!("\n{}", tr("It carries no code.")),
    }
    if let Err(problem) = staged.fits() {
        text += &format!("\n{}", problem.sentence());
        json["not_here"] = json!({"code": problem.code(), "message": problem.sentence()});
    }
    json["fingerprint"] = json!(staged.fingerprint);
    json["size"] = json!(staged.size);
    json["status"] = json!("package");
    Answer::new(text, json)
}
