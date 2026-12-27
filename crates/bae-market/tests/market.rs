//! From an author's folder to a user's BAE: listed, signed, found, fetched, updated, withdrawn.
//! The server is one on this computer, curl is the system's.

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use bae_market::catalog::sign;
use bae_market::{Done, Level, Market, Origin, Problem, Source, Store, enter, pack};
use bae_platform::AppDirs;
use bae_update::signature::public_key;

const SEED: [u8; 32] = [7; 32];
const ID: &str = "org.test.dots";

#[derive(Clone)]
struct Server {
    url: String,
    files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}

impl Server {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let this = Server {
            url: format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port()),
            files: Arc::default(),
        };
        let files = this.files.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut first = String::new();
                let mut lines = BufReader::new(&stream);
                let _ = lines.read_line(&mut first);
                let mut line = String::new();
                while lines.read_line(&mut line).is_ok_and(|n| n > 2) {
                    line.clear();
                }
                let name = first
                    .split(' ')
                    .nth(1)
                    .unwrap_or("/")
                    .trim_start_matches('/');
                let file = files.lock().unwrap().get(name).cloned();
                let (code, body) = match file {
                    Some(body) => ("200 OK", body),
                    None => ("404 Not Found", Vec::new()),
                };
                let head = format!(
                    "HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = (&stream).write_all(head.as_bytes());
                let _ = (&stream).write_all(&body);
            }
        });
        this
    }

    fn put(&self, name: &str, body: impl Into<Vec<u8>>) {
        self.files
            .lock()
            .unwrap()
            .insert(name.to_owned(), body.into());
    }
}

/// An author, the folder `market` of the repository, a server with it, and a user.
struct World {
    root: tempfile::TempDir,
    server: Server,
    market: Market,
}

impl World {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let server = Server::new();
        let mut dirs = AppDirs::under_root(root.path().join("home"));
        dirs.bundled_plugins = None;
        dirs.create_all().unwrap();
        let source = Source {
            // (Nobody is at the first address: the next one is asked.)
            addresses: vec![
                "http://127.0.0.1:9/catalog.signed".into(),
                format!("{}/catalog.signed", server.url),
            ],
            keys: vec![public_key(SEED)],
        };
        Self {
            market: Market::new(&dirs, source),
            root,
            server,
        }
    }

    fn folder(&self) -> PathBuf {
        self.root.path().join("market")
    }

    /// A version by its author, listed in the repository.
    fn enter(&self, version: &str, script: bool) {
        let plugin = self.root.path().join(format!("plugin-{version}"));
        let write = |name: &str, text: &str| {
            let path = plugin.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        let more = match script {
            true => {
                "[script]\nentry = \"main.js\"\n[permissions]\nproject = \"write\"\n[[automation]]\nid = \"go\"\nname = \"Go\"\nentry = \"go\""
            }
            false => "[[preset]]\nid = \"soft\"\nname = \"Soft\"\nfile = \"soft.baepreset\"",
        };
        write(
            "bae-plugin.toml",
            &format!(
                "schema_version = 1\n[plugin]\nid = \"{ID}\"\nversion = \"{version}\"\napi = \"1.0\"\nname = \"Dots\"\ndescription = \"Prints dots.\"\nauthors = [\"Somebody <a@example.com>\"]\nlicense = \"MIT\"\n[market]\ncategory = \"stylize\"\ntags = [\"print\"]\ncover = \"cover.png\"\nchanges = \"New in {version}.\"\n{more}\n"
            ),
        );
        write(
            "locales/zh-CN.toml",
            "[plugin]\nname = \"网点\"\n[market]\ntags = [\"印刷\"]\n",
        );
        write("soft.baepreset", "{}");
        write("main.js", "export function go() {}");
        write("cover.png", "a picture");
        write("LICENSE", "MIT");
        let author = Store::new(&AppDirs::under_root(self.root.path().join("author")));
        let staged = author.stage(&plugin).unwrap();
        let packed = pack(&staged, &plugin.with_extension("baeplugin")).unwrap();
        let staged = author.stage(&packed.file).unwrap();
        enter(&staged, &packed.file, None, &self.folder(), "2026-12-28").unwrap();
    }

    /// What `cargo xtask market` does, and the push.
    fn publish(&self, number: u64, withdrawn: &str) {
        let entry = fs::read_to_string(self.folder().join(format!("entries/{ID}.json"))).unwrap();
        let json = format!(
            "{{\"format\":1,\"number\":{number},\"published\":\"2026-12-28\",\"plugins\":[{entry}],\"withdrawn\":{withdrawn}}}"
        );
        self.server.put("catalog.signed", sign(&json, number, SEED));
        for folder in ["packages", "pictures"] {
            for file in fs::read_dir(self.folder().join(folder)).unwrap() {
                let path = file.unwrap().path();
                let name = path.file_name().unwrap().to_str().unwrap();
                self.server
                    .put(&format!("{folder}/{name}"), fs::read(&path).unwrap());
            }
        }
    }

    fn install(&self) -> Result<Done, Problem> {
        let catalog = self.market.look()?;
        let listing = catalog.get(ID).unwrap();
        let never = AtomicBool::new(false);
        let staged = (self.market).fetch(listing, listing.newest().unwrap(), &never, &|_| {})?;
        self.market.install(staged, None)
    }
}

#[test]
fn a_plug_in_is_listed_found_installed_and_updated() {
    let world = World::new();
    world.enter("1.0.0", false);
    world.publish(1, "{}");
    let catalog = world.market.look().unwrap();
    let found = catalog.search("印刷", None);
    let listing = found[0];
    assert_eq!(
        (listing.name.en.as_str(), listing.name.zh.as_deref()),
        ("Dots", Some("网点"))
    );
    // (The author's address is not on the page.)
    assert_eq!(listing.author.name, "Somebody");
    let newest = listing.newest().unwrap();
    assert_eq!(
        (newest.level, newest.permissions.len()),
        (Level::Content, 0)
    );
    let never = AtomicBool::new(false);
    let cover = world
        .market
        .picture(listing.cover.as_ref().unwrap(), &never)
        .unwrap();
    assert_eq!(fs::read(cover).unwrap(), b"a picture");

    assert_eq!(world.install(), Ok(Done::Installed));
    assert!(world.market.updates(&catalog).is_empty());
    let there = world.market.store.get(ID).unwrap();
    assert!(matches!(there.record.origin, Origin::Catalog(_)));

    world.enter("1.1.0", false);
    world.publish(2, "{}");
    let catalog = world.market.look().unwrap();
    let versions = &catalog.get(ID).unwrap().versions;
    assert_eq!(versions.len(), 2, "the older one stays listed");
    let updates = world.market.updates(&catalog);
    assert_eq!(updates[0].release.changes.en, "New in 1.1.0.");
    assert_eq!(
        world.install(),
        Ok(Done::Instead(semver::Version::new(1, 0, 0)))
    );
    assert!(world.market.updates(&catalog).is_empty());

    // A server that has an old catalog is not believed, one that is away is no loss.
    world.publish(1, "{}");
    assert_eq!(world.market.look().unwrap().number, 2);
    world.server.files.lock().unwrap().clear();
    assert!(matches!(world.market.look(), Err(Problem::Fetching(_))));
    assert_eq!(world.market.known().unwrap().number, 2);
}

#[test]
fn what_is_not_what_was_listed_is_not_installed() {
    let world = World::new();
    world.enter("1.0.0", false);
    world.publish(1, "{}");
    let name = format!("packages/{ID}-1.0.0.baeplugin");
    let mut other = world.server.files.lock().unwrap()[&name].clone();
    *other.last_mut().unwrap() ^= 1;
    world.server.put(&name, other);
    let damaged = Problem::Fetching(bae_update::Problem::Damaged);
    assert_eq!(world.install(), Err(damaged));
    assert!(world.market.store.all().is_empty());
    // A catalog somebody else signed.
    world
        .server
        .put("catalog.signed", sign("{\"number\":9}", 9, [8; 32]));
    assert!(world.market.look().is_err());
    assert_eq!(world.market.known().unwrap().number, 1);
}

#[test]
fn harmful_ones_are_stopped_where_they_are() {
    let world = World::new();
    world.enter("1.0.0", false);
    world.publish(1, "{}");
    world.install().unwrap();
    world.publish(
        2,
        &format!("{{\"{ID}\":{{\"versions\":\"<1.1\",\"why\":{{\"en\":\"It hangs.\"}}}}}}"),
    );
    let catalog = world.market.look().unwrap();
    let stopped = world.market.withdraw(&catalog).unwrap();
    assert_eq!(stopped[0].1.why.en, "It hangs.");
    assert!(!world.market.store.get(ID).unwrap().enabled);
    // It is said once.
    assert!(world.market.withdraw(&catalog).unwrap().is_empty());
}

#[test]
fn a_script_from_the_market_waits_for_the_users_approval() {
    let world = World::new();
    world.enter("1.0.0", true);
    world.publish(1, "{}");
    let catalog = world.market.look().unwrap();
    let release = catalog.get(ID).unwrap().newest().unwrap().clone();
    assert_eq!(release.level, Level::Script);
    assert_eq!(release.permissions, ["project:write"]);
    let Err(Problem::Approval(ask)) = world.install() else {
        panic!("nobody was asked");
    };
    let never = AtomicBool::new(false);
    let listing = catalog.get(ID).unwrap();
    let staged = world
        .market
        .fetch(listing, &release, &never, &|_| {})
        .unwrap();
    let done = world.market.install(staged, Some(&ask.approval));
    assert_eq!(done, Ok(Done::Installed));
}
