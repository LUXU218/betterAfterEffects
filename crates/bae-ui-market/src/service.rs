//! What the market knows and is doing, for whoever shows it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

use bae_market::catalog::Remote;
use bae_market::{Ask, Catalog, Installed, Level, Market, Origin, Problem, Source, Staged, Update};
use bae_plugin::PluginRuntime;

/// A catalog that old is asked for again when the panel is shown.
const FRESH: Duration = Duration::from_secs(30 * 60);
/// Pictures are fetched this many at a time.
const PICTURES_AT_ONCE: usize = 4;

/// A picture of the catalog's.
#[derive(Clone)]
pub enum Picture {
    Coming,
    Ready(Arc<egui::ColorImage>),
    Failed,
}

/// Something being installed.
pub struct Job {
    stop: Arc<AtomicBool>,
    done: Arc<AtomicU64>,
    size: u64,
}

impl Job {
    /// How much of it is here, 0 to 1.
    pub fn progress(&self) -> f32 {
        match self.size {
            0 => 1.0,
            size => (self.done.load(Ordering::Relaxed) as f32 / size as f32).min(1.0),
        }
    }
}

/// A plug-in with code, before it is installed: the user is asked.
pub struct Asked {
    pub staged: Staged,
    pub ask: Ask,
    listed: bool,
}

#[derive(Default)]
pub struct State {
    pub catalog: Option<Arc<Catalog>>,
    /// The catalog is being asked for.
    pub looking: bool,
    /// Why the one shown is an old one, or none.
    pub offline: Option<String>,
    looked: Option<Instant>,
    pub installed: Arc<Vec<Installed>>,
    pub updates: Arc<Vec<Update>>,
    pub jobs: HashMap<String, Job>,
    /// What went wrong the last time, by id.
    pub failed: HashMap<String, String>,
    /// Something was said that concerns no single plug-in.
    pub notice: Option<String>,
    pub asked: Option<Asked>,
    /// A file was given: the panel is to show what comes of it.
    pub show_installed: bool,
}

impl State {
    pub fn installed(&self, id: &str) -> Option<&Installed> {
        self.installed.iter().find(|i| i.id() == id)
    }

    pub fn update(&self, id: &str) -> Option<&Update> {
        self.updates.iter().find(|u| u.installed.id() == id)
    }
}

pub struct Service {
    market: Market,
    runtime: Option<PluginRuntime>,
    dirs: Vec<bae_plugin::PluginDir>,
    state: Mutex<State>,
    pictures: Mutex<HashMap<String, Picture>>,
    wanted: Mutex<Option<mpsc::Sender<Remote>>>,
    /// Draws the window again, and tells the rest of BAE when plug-ins came or went.
    changed: Box<dyn Fn(Changed) + Send + Sync>,
}

/// What is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Changed {
    /// Something to see is another.
    Shown,
    /// Plug-ins came or went: menus and lists of presets are to be made anew.
    PlugIns,
}

impl Service {
    pub fn start(
        dirs: &bae_platform::AppDirs,
        source: Source,
        runtime: Option<PluginRuntime>,
        changed: impl Fn(Changed) + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            market: Market::new(dirs, source),
            runtime,
            dirs: bae_plugin::plugin_dirs(dirs),
            state: Mutex::default(),
            pictures: Mutex::default(),
            wanted: Mutex::default(),
            changed: Box::new(changed),
        })
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    fn told(&self) {
        (self.changed)(Changed::Shown);
    }

    fn thread(self: &Arc<Self>, name: &str, work: impl FnOnce(&Arc<Self>) + Send + 'static) {
        let me = self.clone();
        let thread = std::thread::Builder::new().name(name.into());
        if let Err(error) = thread.spawn(move || work(&me)) {
            tracing::warn!("{name}: {error}");
        }
    }

    /// The panel is shown: asks for the catalog when there is none or an old one.
    pub fn shown(self: &Arc<Self>) {
        let state = self.state();
        let fresh = state.looked.is_some_and(|t| t.elapsed() < FRESH);
        drop(state);
        if !fresh {
            self.look();
        }
    }

    /// Asks for the catalog now.
    pub fn look(self: &Arc<Self>) {
        let mut state = self.state();
        if std::mem::replace(&mut state.looking, true) {
            return;
        }
        state.looked = Some(Instant::now());
        drop(state);
        self.thread("bae-market-look", |me| {
            // The one of the last time is there at once.
            if me.state().catalog.is_none() {
                let known = me.market.known().map(Arc::new);
                me.state().catalog = known;
                me.read_installed();
                me.told();
            }
            let looked = me.market.look();
            let mut offline = None;
            match looked {
                Ok(catalog) => {
                    me.withdraw(&catalog);
                    me.state().catalog = Some(Arc::new(catalog));
                }
                Err(problem) => offline = Some(problem.sentence()),
            }
            let mut state = me.state();
            state.offline = offline;
            state.looking = false;
            drop(state);
            me.read_installed();
            me.told();
        });
    }

    fn withdraw(&self, catalog: &Catalog) {
        let stopped = self.market.withdraw(catalog).unwrap_or_else(|problem| {
            tracing::warn!("withdrawn plug-ins: {}", problem.sentence());
            Vec::new()
        });
        if stopped.is_empty() {
            return;
        }
        let said = stopped.iter().map(|(plugin, why)| {
            bae_ui::tr("{name} was withdrawn and is not loaded any more: {why}")
                .replace("{name}", crate::panel::name_of(plugin))
                .replace("{why}", why.why.get())
        });
        self.state().notice = Some(said.collect::<Vec<_>>().join("\n"));
        self.load_again();
    }

    /// What is installed, read from the disk.
    fn read_installed(&self) {
        let installed = Arc::new(self.market.store.all());
        let catalog = self.state().catalog.clone();
        let updates = catalog.map(|c| self.market.updates(&c)).unwrap_or_default();
        let mut state = self.state();
        state.installed = installed;
        state.updates = Arc::new(updates);
    }

    /// The running BAE loads what is new and forgets what is gone.
    fn load_again(&self) {
        if let Some(runtime) = &self.runtime {
            let (found, gone) = runtime.search_again(&self.dirs);
            tracing::info!("plug-ins: {found} effects new, {gone} gone");
        }
        self.read_installed();
        (self.changed)(Changed::PlugIns);
    }

    /// Fetches the newest version of a plug-in and installs it. With code in it, the user is
    /// asked in between.
    pub fn install(self: &Arc<Self>, id: &str) {
        let mut state = self.state();
        let listing = (state.catalog.as_ref()).and_then(|c| c.get(id)).cloned();
        let Some((listing, release)) = listing.and_then(|l| Some((l.clone(), l.newest()?.clone())))
        else {
            return;
        };
        if state.jobs.contains_key(id) {
            return;
        }
        state.failed.remove(id);
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicU64::new(0));
        let size = release.package.size;
        state.jobs.insert(
            id.to_owned(),
            Job {
                stop: stop.clone(),
                done: done.clone(),
                size,
            },
        );
        drop(state);
        self.thread("bae-market-install", move |me| {
            let at = |bytes| {
                if done.swap(bytes, Ordering::Relaxed) != bytes {
                    me.told();
                }
            };
            let fetched = me.market.fetch(&listing, &release, &stop, &at);
            let result = fetched.and_then(|staged| me.put(staged, true));
            me.finish(&listing.id, result);
        });
    }

    /// Installs a `.baeplugin` or a folder the user gave.
    pub fn install_file(self: &Arc<Self>, path: PathBuf) {
        self.thread("bae-market-file", move |me| {
            let result = me.market.store.stage(&path).and_then(|s| me.put(s, false));
            if let Err(problem) = result {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                me.state().notice = Some(format!("{name}: {}", problem.sentence()));
            }
            me.told();
        });
    }

    /// Installs it, or has the user asked. `false`: they are being asked.
    fn put(&self, staged: Staged, listed: bool) -> Result<bool, Problem> {
        staged.fits()?;
        if let Some(ask) = staged.ask() {
            // (An update that wants what was approved already.)
            let before = self.market.store.get(staged.id()).ok();
            let approved = before.and_then(|b| b.record.approval);
            if approved.as_deref() != Some(ask.approval.as_str()) {
                self.state().asked = Some(Asked {
                    staged,
                    ask,
                    listed,
                });
                return Ok(false);
            }
        }
        self.put_approved(staged, listed, None)?;
        Ok(true)
    }

    fn put_approved(
        &self,
        staged: Staged,
        listed: bool,
        approval: Option<&str>,
    ) -> Result<(), Problem> {
        match listed {
            true => self.market.install(staged, approval)?,
            false => self.market.store.install(staged, Origin::File, approval)?,
        };
        self.load_again();
        Ok(())
    }

    fn finish(&self, id: &str, result: Result<bool, Problem>) {
        let mut state = self.state();
        if !matches!(result, Ok(false)) {
            state.jobs.remove(id);
        }
        match result {
            Err(Problem::Fetching(bae_update::Problem::Stopped)) | Ok(_) => {}
            Err(problem) => {
                tracing::warn!("{id} is not installed: {problem:?}");
                state.failed.insert(id.to_owned(), problem.sentence());
            }
        }
        drop(state);
        self.told();
    }

    /// The user's answer to [`State::asked`].
    pub fn answer(self: &Arc<Self>, yes: bool) {
        let Some(asked) = self.state().asked.take() else {
            return;
        };
        let id = asked.staged.id().to_owned();
        if !yes {
            self.finish(&id, Ok(true));
            return;
        }
        self.thread("bae-market-install", move |me| {
            let approval = asked.ask.approval.clone();
            let done = me.put_approved(asked.staged, asked.listed, Some(&approval));
            me.finish(&id, done.map(|()| true));
        });
    }

    pub fn stop(&self, id: &str) {
        if let Some(job) = self.state().jobs.get(id) {
            job.stop.store(true, Ordering::Relaxed);
        }
    }

    pub fn update_all(self: &Arc<Self>) {
        let updates = self.state().updates.clone();
        for update in updates.iter() {
            self.install(update.installed.id());
        }
    }

    pub fn remove(self: &Arc<Self>, id: &str) {
        let id = id.to_owned();
        self.thread("bae-market-remove", move |me| {
            let result = me.market.store.remove(&id).map(|_| true);
            me.load_again();
            me.finish(&id, result);
        });
    }

    pub fn enable(self: &Arc<Self>, id: &str, enabled: bool) {
        let id = id.to_owned();
        self.thread("bae-market-enable", move |me| {
            let result = me.market.store.enable(&id, enabled);
            me.load_again();
            me.finish(&id, result.map(|_| true));
        });
    }

    /// A picture of the catalog's, fetched when it is asked for the first time.
    pub fn picture(self: &Arc<Self>, picture: &Remote) -> Picture {
        let mut pictures = self.pictures.lock().unwrap();
        if let Some(there) = pictures.get(&picture.sha256) {
            return there.clone();
        }
        pictures.insert(picture.sha256.clone(), Picture::Coming);
        drop(pictures);
        let mut wanted = self.wanted.lock().unwrap();
        let sender = wanted.get_or_insert_with(|| self.fetch_pictures());
        let _ = sender.send(picture.clone());
        Picture::Coming
    }

    #[cfg(test)]
    pub fn all_pictures(&self) -> bool {
        let pictures = self.pictures.lock().unwrap();
        !pictures.values().any(|p| matches!(p, Picture::Coming))
    }

    fn fetch_pictures(self: &Arc<Self>) -> mpsc::Sender<Remote> {
        let (sender, wanted) = mpsc::channel::<Remote>();
        let wanted = Arc::new(Mutex::new(wanted));
        for _ in 0..PICTURES_AT_ONCE {
            let wanted = wanted.clone();
            // (It holds no service: it ends with it.)
            let me = Arc::downgrade(self);
            let work = move || {
                loop {
                    let next = wanted.lock().unwrap().recv();
                    let (Ok(picture), Some(me)) = (next, me.upgrade()) else {
                        return;
                    };
                    let image = me.load_picture(&picture);
                    let image = image.map_or(Picture::Failed, |i| Picture::Ready(Arc::new(i)));
                    me.pictures.lock().unwrap().insert(picture.sha256, image);
                    me.told();
                }
            };
            let thread = std::thread::Builder::new().name("bae-market-pictures".into());
            if let Err(error) = thread.spawn(work) {
                tracing::warn!("pictures of the market: {error}");
            }
        }
        sender
    }

    fn load_picture(&self, picture: &Remote) -> Option<egui::ColorImage> {
        let never = AtomicBool::new(false);
        let path = self.market.picture(picture, &never);
        let path = path.inspect_err(|e| tracing::info!("{}: {}", picture.url, e.sentence()));
        let bytes = std::fs::read(path.ok()?).ok()?;
        let (width, height, rgba) = match bae_media::still::rgba8(&bytes) {
            Some(decoded) => decoded.ok()?,
            None => read_png(&bytes)?,
        };
        let size = [width as usize, height as usize];
        Some(egui::ColorImage::from_rgba_unmultiplied(size, &rgba))
    }
}

/// Width, height and RGBA, 8 bits each.
fn read_png(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(
        png::Transformations::normalize_to_color8() | png::Transformations::ALPHA,
    );
    let mut reader = decoder.read_info().ok()?;
    let mut data = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut data).ok()?;
    data.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => data,
        png::ColorType::GrayscaleAlpha => (data.as_chunks::<2>().0.iter())
            .flat_map(|[v, a]| [*v, *v, *v, *a])
            .collect(),
        _ => return None,
    };
    Some((info.width, info.height, rgba))
}

/// Whether something of this level is asked about first.
pub(crate) fn has_code(level: Level) -> bool {
    level != Level::Content
}
