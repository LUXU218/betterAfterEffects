//! What can go wrong, in the user's words.

use std::io;
use std::path::PathBuf;

use bae_i18n::tr;
use bae_plugin::Diagnostic;
use bae_plugin::manifest::Misfit;

use crate::Ask;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// There is no `bae-plugin.toml`.
    NotAPackage,
    /// Not a zip, or a broken one.
    Unreadable(String),
    /// A file no plug-in has a use for: a program, say.
    File(String),
    /// Not every system can have a file of that name.
    Name(String),
    TooLarge,
    /// It does not load. (What is wrong is for its author.)
    Invalid(Vec<Diagnostic>),
    /// For another version of BAE or another system.
    Misfit(Misfit),
    /// The id is one of BAE's own.
    Reserved(String),
    /// It is a program: those are not installed yet.
    Native,
    /// It carries code, and the user was not asked, or approved something else.
    Approval(Box<Ask>),
    /// No plug-in of that id is installed.
    NotInstalled(String),
    /// It was not installed: somebody put it there.
    ByHand(PathBuf),
    /// The catalog has nothing of that id for this BAE.
    NotInCatalog(String),
    /// The catalog is not signed by who should have.
    NotSigned,
    /// It is signed, and cannot be read.
    Catalog(String),
    /// It is for a newer BAE.
    NewerCatalog,
    /// Something the catalog needs is not in the package.
    Listing(String),
    /// On the way here.
    Fetching(bae_update::Problem),
    /// Another BAE is installing something.
    Busy,
    NoSpace,
    NoPermission(PathBuf),
    Other(String),
}

impl From<io::Error> for Problem {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Problem::NoSpace,
            io::ErrorKind::PermissionDenied => Problem::NoPermission(PathBuf::new()),
            _ => Problem::Other(error.to_string()),
        }
    }
}

impl Problem {
    /// The same with the folder nothing could be written into.
    pub(crate) fn at(self, folder: &std::path::Path) -> Self {
        match self {
            Problem::NoPermission(at) if at.as_os_str().is_empty() => {
                Problem::NoPermission(folder.to_owned())
            }
            other => other,
        }
    }

    /// For programs and agents.
    pub fn code(&self) -> &'static str {
        match self {
            Problem::NotAPackage => "not_a_plugin",
            Problem::Unreadable(_) => "unreadable",
            Problem::File(_) => "file_not_allowed",
            Problem::Name(_) => "bad_file_name",
            Problem::TooLarge => "too_large",
            Problem::Invalid(_) => "invalid",
            Problem::Misfit(_) => "not_for_this_bae",
            Problem::Reserved(_) => "reserved_id",
            Problem::Native => "native_not_supported",
            Problem::Approval(_) => "approval_required",
            Problem::NotInstalled(_) => "not_installed",
            Problem::ByHand(_) => "put_there_by_hand",
            Problem::NotInCatalog(_) => "not_in_catalog",
            Problem::NotSigned | Problem::Catalog(_) => "bad_catalog",
            Problem::NewerCatalog => "catalog_needs_newer_bae",
            Problem::Listing(_) => "not_complete",
            Problem::Fetching(bae_update::Problem::Damaged) => "damaged",
            Problem::Fetching(bae_update::Problem::Stopped) => "stopped",
            Problem::Fetching(_) => "no_connection",
            Problem::Busy => "busy",
            Problem::NoSpace => "no_space",
            Problem::NoPermission(_) => "no_permission",
            Problem::Other(_) => "failed",
        }
    }

    /// Whether the package is at fault, whatever computer it is on.
    pub fn of_the_package(&self) -> bool {
        matches!(
            self,
            Problem::NotAPackage
                | Problem::Unreadable(_)
                | Problem::File(_)
                | Problem::Name(_)
                | Problem::TooLarge
                | Problem::Invalid(_)
                | Problem::Reserved(_)
                | Problem::Listing(_)
        )
    }

    pub fn sentence(&self) -> String {
        let with = |text: &str, what: &str| tr(text).replace("{what}", what);
        let path = |p: &PathBuf| p.display().to_string();
        match self {
            Problem::NotAPackage => tr("This is not a BAE plug-in: there is no bae-plugin.toml in it.").into(),
            Problem::Unreadable(why) => with("The file cannot be read: {what}", why),
            Problem::File(name) => with("Not installed: “{what}” in it is a kind of file no plug-in may have.", name),
            Problem::Name(name) => with("Not installed: not every system can have a file named “{what}”.", name),
            Problem::TooLarge => tr("Not installed: it is larger than a plug-in may be.").into(),
            Problem::Invalid(all) => {
                let first = all.first().map(ToString::to_string).unwrap_or_default();
                with("Not installed: the plug-in does not load. For its author: {what}", &first)
            }
            Problem::Misfit(Misfit::Version(needs)) => {
                with("Not installed: it is for BAE {what}.", needs)
                    + &with(" This is {what}.", bae_platform::VERSION)
            }
            Problem::Misfit(Misfit::Platform(needs)) => with("Not installed: it is only for {what}.", needs),
            Problem::Reserved(id) => with("Not installed: “{what}” is an id of BAE's own.", id),
            Problem::Native => tr("Not installed: it is a program of its own (native code), and BAE installs none yet.").into(),
            Problem::Approval(_) => tr("Not installed: it carries code, so you have to approve it first.").into(),
            Problem::NotInstalled(id) => with("“{what}” is not installed.", id),
            Problem::ByHand(folder) => with("Somebody put this plug-in there by hand, BAE does not delete it: {what}", &path(folder)),
            Problem::NotInCatalog(id) => with("The plug-in market has no “{what}” for this BAE.", id),
            Problem::NotSigned => tr("The list of the plug-in market is not the real one. It was not used.").into(),
            Problem::Catalog(why) => with("The list of the plug-in market cannot be read: {what}", why),
            Problem::NewerCatalog => tr("The plug-in market needs a newer BAE. Update BAE first.").into(),
            Problem::Listing(what) => with("For the plug-in market the package still needs: {what}", what),
            Problem::Fetching(bae_update::Problem::Damaged) => tr("Not installed: what was downloaded is not what the plug-in market has. It was deleted.").into(),
            Problem::Fetching(bae_update::Problem::Stopped) => tr("The download was stopped.").into(),
            Problem::Fetching(bae_update::Problem::NoConnection(why)) => with("The plug-in market does not answer. {what}", why).trim_end().to_owned(),
            Problem::Fetching(bae_update::Problem::NoSpace) => tr("There is not enough disk space.").into(),
            Problem::Fetching(bae_update::Problem::NoPackage) => tr("The file is not there any more. Look again later.").into(),
            Problem::Fetching(other) => with("It did not work: {what}", &format!("{other:?}")),
            Problem::Busy => tr("Another BAE is installing something. Try again in a moment.").into(),
            Problem::NoSpace => tr("There is not enough disk space.").into(),
            Problem::NoPermission(folder) => with("BAE may not write into this folder: {what}", &path(folder)),
            Problem::Other(why) => with("It did not work: {what}", why),
        }
    }
}
