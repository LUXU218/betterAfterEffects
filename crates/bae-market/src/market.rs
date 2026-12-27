//! The market: the catalog fetched and kept, and plug-ins installed from it.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use bae_platform::AppDirs;
use bae_platform::settings::write_atomic;
use bae_update::signature::{from_hex, measure};
use bae_update::{Problem as Fetching, fetch};

use crate::catalog::{Catalog, Listing, Release, Remote, Withdrawn, Words};
use crate::github::Found;
use crate::{Done, Installed, Level, Origin, Problem, Staged, Store};

/// Where the catalog is. The next one is asked when one does not answer; all of them serve the
/// same signed file. One more is one more line.
pub const CATALOGS: &[&str] = &[
    // (A branch of its own: nobody but the machines that publish write there.)
    "https://raw.githubusercontent.com/FELIXDAD/betterAfterEffects/market/catalog.signed",
    // For where GitHub does not answer. It has the packages of others, too.
    "https://rimlight.studio/bae/market/catalog.signed",
];

/// Whose catalogs count. The private half is with whoever publishes (`cargo xtask market`); it
/// is another key than that of BAE's releases.
const KEYS: &[&str] = &["ca7694e2aafeef31e834a140ec40393b061ed6a30a1d4c5ac39f20f14bd34865"];

const LARGEST_CATALOG: u64 = 8 << 20;
const LARGEST_PICTURE: u64 = 2 << 20;

/// Where a catalog comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// What is installed from here is updated from here, wherever that is by then.
    pub name: String,
    pub addresses: Vec<String>,
    pub keys: Vec<[u8; 32]>,
    /// Where repositories are: only tests have another.
    pub github: String,
}

impl Source {
    /// BAE's own.
    pub fn bae() -> Self {
        // (Another only in a program that was compiled to try it, as in `bae_update`.)
        const ADDRESS: Option<&str> = option_env!("BAE_MARKET_CATALOG");
        const KEY: Option<&str> = option_env!("BAE_MARKET_KEY");
        let (addresses, keys) = match (&ADDRESS, &KEY) {
            (Some(address), Some(key)) => {
                (std::slice::from_ref(address), std::slice::from_ref(key))
            }
            _ => (CATALOGS, KEYS),
        };
        let key = |key: &&str| from_hex(key)?.try_into().ok();
        Self {
            name: "bae".into(),
            addresses: addresses.iter().map(|a| (*a).to_owned()).collect(),
            keys: keys.iter().filter_map(key).collect(),
            github: "https://github.com".into(),
        }
    }
}

/// Finding and installing. Everything here waits for the net or the disk: off the UI thread.
#[derive(Clone, Debug)]
pub struct Market {
    pub store: Store,
    pub(crate) source: Source,
    /// What was fetched: the catalog, pictures, packages on their way.
    pub(crate) folder: PathBuf,
}

/// A newer version of something that is installed.
#[derive(Clone, Debug)]
pub struct Update {
    pub installed: Installed,
    pub version: semver::Version,
    /// What is new, as far as its author wrote it down.
    pub changes: Words,
    pub from: UpdateFrom,
}

impl Update {
    /// Whether it may look otherwise than the installed one: its author says so with another
    /// first number (`1.9` to `2.0`, or `0.2` to `0.3`).
    pub fn is_major(&self) -> bool {
        !same_major(&self.installed.record.version, &self.version)
    }

    /// Whether it is installed without a question: it draws what the old one did, has no code
    /// as far as anybody says, and is not one the user went back from.
    pub fn comes_by_itself(&self) -> bool {
        let level = match &self.from {
            UpdateFrom::Market(from) => Some(from.1.level),
            UpdateFrom::GitHub(found) => found.note.as_ref().map(|n| n.release.level),
        };
        !self.is_major()
            && level.is_none_or(|l| l == Level::Content)
            && self.installed.record.unwanted.as_ref() != Some(&self.version)
    }

    /// How large the download is, if somebody says.
    pub fn size(&self) -> Option<u64> {
        match &self.from {
            UpdateFrom::Market(from) => Some(from.1.package.size),
            UpdateFrom::GitHub(found) => found.size(),
        }
    }
}

/// Whether `new` draws what `old` did, by their numbers.
fn same_major(old: &semver::Version, new: &semver::Version) -> bool {
    let first = |v: &semver::Version| match v.major {
        0 => (0, v.minor),
        major => (major, 0),
    };
    first(old) == first(new)
}

/// Where a newer version comes from: the place the installed one is from, no other.
#[derive(Clone, Debug)]
pub enum UpdateFrom {
    Market(Box<(Listing, Release)>),
    GitHub(Box<Found>),
}

impl Market {
    pub fn new(dirs: &AppDirs, source: Source) -> Self {
        Self {
            store: Store::new(dirs),
            source,
            folder: dirs.cache.join("market"),
        }
    }

    fn kept(&self) -> PathBuf {
        self.folder.join("catalog.signed")
    }

    /// The catalog as it was the last time, without asking anybody.
    pub fn known(&self) -> Option<Catalog> {
        let text = fs::read_to_string(self.kept()).ok()?;
        Catalog::read(&text, &self.source.keys).ok()
    }

    /// The catalog as it is now, from the first address that has it.
    pub fn look(&self) -> Result<Catalog, Problem> {
        let known = self.known();
        let (mut problem, mut old) = (None, false);
        for address in &self.source.addresses {
            let read = fetch::text(address, LARGEST_CATALOG).map_err(|error| match error {
                Fetching::NoPackage => Problem::NoCatalog,
                error => Problem::Fetching(error),
            });
            let read = read.and_then(|text| {
                let catalog = Catalog::read(&text, &self.source.keys)?;
                Ok((catalog, text))
            });
            match read {
                // (A server that has not heard of the newest one yet, or keeps it back.)
                Ok((catalog, _)) if known.as_ref().is_some_and(|k| k.number > catalog.number) => {
                    old = true;
                }
                Ok((catalog, text)) => {
                    if let Err(error) = write_atomic(&self.kept(), text.as_bytes()) {
                        tracing::warn!("the catalog is not kept: {error}");
                    }
                    return Ok(catalog);
                }
                Err(error) => {
                    tracing::info!("{address}: {error:?}");
                    problem.get_or_insert(error);
                }
            }
        }
        match (known, problem) {
            (Some(known), _) if old => Ok(known),
            (_, Some(problem)) => Err(problem),
            (_, None) => Err(Problem::Fetching(Fetching::NoRelease)),
        }
    }

    /// The folders of the catalogs: what is beside them has a relative address.
    fn beside(&self) -> Vec<String> {
        let folder = |a: &String| Some(a.rsplit_once('/')?.0.to_owned());
        self.source.addresses.iter().filter_map(folder).collect()
    }

    /// A file as `to`, whole and the right one: from where it says, and from the folders `beside`,
    /// where one that is somewhere else has the name `named`.
    fn get(
        &self,
        file: &Remote,
        beside: &[String],
        named: Option<&str>,
        to: &Path,
        stop: &AtomicBool,
        at: &dyn Fn(u64),
    ) -> Result<(), Problem> {
        let right = |path: &Path| {
            measure(path).is_ok_and(|(size, sha256)| size == file.size && sha256 == file.sha256)
        };
        if right(to) {
            return Ok(());
        }
        if let Some(folder) = to.parent() {
            fs::create_dir_all(folder)?;
        }
        let part = to.with_extension("part");
        // (What the first one said is what is told: it is where the file belongs.)
        let mut problem = None;
        let own = file.url.starts_with("https://").then(|| file.url.clone());
        let name = if own.is_some() {
            named
        } else {
            Some(file.url.as_str())
        };
        let beside = name
            .into_iter()
            .flat_map(|name| beside.iter().map(move |b| format!("{b}/{name}")));
        let places = own.into_iter().chain(beside);
        for url in places {
            match fetch::file(&url, &part, file.size, stop, at) {
                Err(Fetching::Stopped) => return Err(Problem::Fetching(Fetching::Stopped)),
                Err(error) => {
                    problem.get_or_insert(error);
                }
                Ok(()) if right(&part) => {
                    fs::rename(&part, to)?;
                    return Ok(());
                }
                Ok(()) => {
                    // Somebody else's file: nothing of it stays.
                    let _ = fs::remove_file(&part);
                    problem.get_or_insert(Fetching::Damaged);
                }
            }
        }
        let problem = problem.unwrap_or(Fetching::NoConnection(String::new()));
        Err(Problem::Fetching(problem))
    }

    /// Where a picture is once it was fetched.
    pub fn picture_path(&self, picture: &Remote) -> PathBuf {
        let plain = |s: &str| {
            s.chars()
                .filter(char::is_ascii_hexdigit)
                .collect::<String>()
        };
        self.folder.join("pictures").join(plain(&picture.sha256))
    }

    pub fn picture(&self, picture: &Remote, stop: &AtomicBool) -> Result<PathBuf, Problem> {
        if picture.size > LARGEST_PICTURE {
            return Err(Problem::TooLarge);
        }
        let to = self.picture_path(picture);
        self.get(picture, &self.beside(), None, &to, stop, &|_| {})?;
        Ok(to)
    }

    /// Fetches a version and unpacks it to be looked at. What is in it has to be what the
    /// catalog says it is.
    pub fn fetch(
        &self,
        listing: &Listing,
        release: &Release,
        stop: &AtomicBool,
        at: &dyn Fn(u64),
    ) -> Result<Staged, Problem> {
        self.bring(&listing.id, release, &self.beside(), stop, at)
    }

    /// The same with a package that is in one of the folders `beside`.
    pub(crate) fn bring(
        &self,
        id: &str,
        release: &Release,
        beside: &[String],
        stop: &AtomicBool,
        at: &dyn Fn(u64),
    ) -> Result<Staged, Problem> {
        if release.package.size > crate::files::MOST_BYTES {
            return Err(Problem::TooLarge);
        }
        // (It becomes the name of a file.)
        if bae_plugin::id::check_plugin_id(id).is_err() {
            return Err(Problem::Fetching(Fetching::Damaged));
        }
        let name = format!("{id}-{}.{}", release.version, crate::pack::EXTENSION);
        let package = self.folder.join("packages").join(&name);
        let named = format!("packages/{name}");
        self.get(&release.package, beside, Some(&named), &package, stop, at)?;
        let staged = self.store.stage(&package);
        let _ = fs::remove_file(&package);
        let staged = staged?;
        let same = staged.id() == id
            && *staged.package.version() == release.version
            && staged.fingerprint == release.fingerprint
            && staged.level() == release.level;
        match same {
            true => Ok(staged),
            false => Err(Problem::Fetching(Fetching::Damaged)),
        }
    }

    /// Where what [`Self::fetch`] brings is from.
    pub fn origin(&self) -> Origin {
        Origin::Catalog(self.source.name.clone())
    }

    /// Installs what [`Self::fetch`] brought.
    pub fn install(&self, staged: Staged, approval: Option<&str>) -> Result<Done, Problem> {
        self.store.install(staged, self.origin(), approval)
    }

    /// What there is a newer version of, among what came from this catalog. For what came from a
    /// repository see [`Self::follow`].
    pub fn updates(&self, catalog: &Catalog) -> Vec<Update> {
        let ours = self.origin();
        let installed = self.store.all().into_iter();
        let newer = installed.filter_map(|installed| {
            let from_here = match &installed.record.origin {
                // (It came from its repository before that was in the market.)
                Origin::GitHub { repository, .. } => catalog.has_from(installed.id(), repository),
                origin => *origin == ours,
            };
            let listing = catalog.get(installed.id()).filter(|_| from_here)?;
            let now = &installed.record.version;
            // (The newest that draws the same, and only after that one that may not.)
            let release = (listing.versions.iter())
                .filter(|r| r.fits() && r.version > *now)
                .max_by_key(|r| (same_major(now, &r.version), r.version.clone()))?;
            Some(Update {
                version: release.version.clone(),
                changes: release.changes.clone(),
                from: UpdateFrom::Market(Box::new((listing.clone(), release.clone()))),
                installed,
            })
        });
        newer.collect()
    }

    /// Fetches a newer version, to be installed with the origin that comes with it.
    pub fn fetch_update(
        &self,
        update: &Update,
        catalog: Option<&Catalog>,
        stop: &AtomicBool,
        at: &dyn Fn(u64),
    ) -> Result<(Staged, Origin), Problem> {
        match &update.from {
            UpdateFrom::Market(from) => {
                let staged = self.fetch(&from.0, &from.1, stop, at)?;
                Ok((staged, self.origin()))
            }
            UpdateFrom::GitHub(found) => {
                let staged = self.fetch_found(found, catalog, stop, at)?;
                // (Somebody else's plug-in took its place there.)
                match staged.id() == update.installed.id() {
                    true => Ok((staged, found.origin())),
                    false => Err(Problem::NotAsNoted),
                }
            }
        }
    }

    /// Stops what the catalog says does harm from being loaded, wherever it came from. Which
    /// that were and why, the first time.
    pub fn withdraw(&self, catalog: &Catalog) -> Result<Vec<(Installed, Withdrawn)>, Problem> {
        let mut stopped = Vec::new();
        for installed in self.store.all() {
            let repository = installed.record.origin.repository();
            let version = &installed.record.version;
            if let Some(why) = catalog.stopped(installed.id(), version, repository)
                && self.store.enable(installed.id(), false)?
            {
                stopped.push((installed, why.clone()));
            }
        }
        Ok(stopped)
    }
}
