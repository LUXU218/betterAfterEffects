//! The market: the catalog fetched and kept, and plug-ins installed from it.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use bae_platform::AppDirs;
use bae_platform::settings::write_atomic;
use bae_update::signature::{from_hex, measure};
use bae_update::{Problem as Fetching, fetch};

use crate::catalog::{Catalog, Listing, Release, Remote, Withdrawn};
use crate::{Done, Installed, Origin, Problem, Staged, Store};

/// Where the catalog is. The next one is asked when one does not answer; all of them serve the
/// same signed file. One more is one more line.
pub const CATALOGS: &[&str] = &[
    "https://raw.githubusercontent.com/FELIXDAD/betterAfterEffects/dev/market/catalog.signed",
    // For where GitHub does not answer: to be added.
];

/// Whose catalogs count. The private half is with whoever publishes (`cargo xtask market`); it
/// is another key than that of BAE's releases.
const KEYS: &[&str] = &["ca7694e2aafeef31e834a140ec40393b061ed6a30a1d4c5ac39f20f14bd34865"];

const LARGEST_CATALOG: u64 = 8 << 20;
const LARGEST_PICTURE: u64 = 2 << 20;

/// Where a catalog comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub addresses: Vec<String>,
    pub keys: Vec<[u8; 32]>,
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
            addresses: addresses.iter().map(|a| (*a).to_owned()).collect(),
            keys: keys.iter().filter_map(key).collect(),
        }
    }
}

/// Finding and installing. Everything here waits for the net or the disk: off the UI thread.
#[derive(Clone, Debug)]
pub struct Market {
    pub store: Store,
    source: Source,
    /// What was fetched: the catalog, pictures, packages on their way.
    folder: PathBuf,
}

/// A newer version of something that is installed.
#[derive(Clone, Debug)]
pub struct Update {
    pub installed: Installed,
    pub listing: Listing,
    pub release: Release,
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
            let read = fetch::text(address, LARGEST_CATALOG).map_err(Problem::Fetching);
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

    /// A file of the catalog's as `to`, whole and the right one.
    fn get(
        &self,
        file: &Remote,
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
        let mut problem = Problem::Fetching(Fetching::NoConnection(String::new()));
        // Beside each of the catalogs, unless it says where.
        let places: Vec<String> = match file.url.starts_with("https://") {
            true => vec![file.url.clone()],
            false => (self.source.addresses.iter())
                .filter_map(|a| Some(format!("{}/{}", a.rsplit_once('/')?.0, file.url)))
                .collect(),
        };
        for url in places {
            match fetch::file(&url, &part, file.size, stop, at) {
                Err(Fetching::Stopped) => return Err(Problem::Fetching(Fetching::Stopped)),
                Err(error) => problem = Problem::Fetching(error),
                Ok(()) if right(&part) => {
                    fs::rename(&part, to)?;
                    return Ok(());
                }
                Ok(()) => {
                    // Somebody else's file: nothing of it stays.
                    let _ = fs::remove_file(&part);
                    problem = Problem::Fetching(Fetching::Damaged);
                }
            }
        }
        Err(problem)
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
        self.get(picture, &to, stop, &|_| {})?;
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
        if release.package.size > crate::files::MOST_BYTES {
            return Err(Problem::TooLarge);
        }
        let package = self.folder.join("packages").join(format!(
            "{}-{}.{}",
            listing.id,
            release.version,
            crate::pack::EXTENSION
        ));
        self.get(&release.package, &package, stop, at)?;
        let staged = self.store.stage(&package);
        let _ = fs::remove_file(&package);
        let staged = staged?;
        let same = staged.id() == listing.id
            && *staged.package.version() == release.version
            && staged.fingerprint == release.fingerprint
            && staged.level() == release.level;
        match same {
            true => Ok(staged),
            false => Err(Problem::Fetching(Fetching::Damaged)),
        }
    }

    /// Installs what [`Self::fetch`] brought.
    pub fn install(&self, staged: Staged, approval: Option<&str>) -> Result<Done, Problem> {
        let address = self.source.addresses.first().cloned().unwrap_or_default();
        self.store
            .install(staged, Origin::Catalog(address), approval)
    }

    /// What there is a newer version of, among what came from this catalog.
    pub fn updates(&self, catalog: &Catalog) -> Vec<Update> {
        let address = self.source.addresses.first().cloned().unwrap_or_default();
        let ours = Origin::Catalog(address);
        let installed = self.store.all().into_iter();
        let newer = installed.filter_map(|installed| {
            if installed.record.origin != ours {
                return None;
            }
            let listing = catalog.get(installed.id())?;
            let release = listing.newest()?;
            (release.version > installed.record.version).then(|| Update {
                listing: listing.clone(),
                release: release.clone(),
                installed,
            })
        });
        newer.collect()
    }

    /// Stops what the catalog says does harm from being loaded, wherever it came from. Which
    /// that were and why, the first time.
    pub fn withdraw(&self, catalog: &Catalog) -> Result<Vec<(Installed, Withdrawn)>, Problem> {
        let mut stopped = Vec::new();
        for installed in self.store.all() {
            if let Some(why) = catalog.withdrawn.get(installed.id())
                && why.is(&installed.record.version)
                && self.store.enable(installed.id(), false)?
            {
                stopped.push((installed, why.clone()));
            }
        }
        Ok(stopped)
    }
}
