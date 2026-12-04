//! The font manager (RSB-112): which families are installed and where they come from, searching
//! the font store, adding the user's own font files, removing the fonts the store downloaded, and
//! what a font's licence says about embedding it in exports. Desktop only.
//!
//! The commands (`font.installed`, `font.search`, `font.info`, `font.add`, `font.forget`,
//! `font.remove`, `font.manager`) are what the Fonts window drives, and what the CLI and MCP get.
//! Downloading stays in [`super::download`]: it needs the user's consent, which only the window
//! can give.
//!
//! Two kinds of fonts are the app's, and they are kept apart. The fonts the store downloaded live
//! in Reißbrett's font cache (`reissbrett/Fonts` in the system's cache folder); `font.remove`
//! deletes them from there. The user's own fonts are **not copied** anywhere: `font.add` lists the
//! file or folder where it is (`reissbrett_text::userfonts`) and the font scan reads it; `font.forget`
//! takes it off the list and never deletes the user's file. Reading the file to add goes through the
//! automation roots like any command's files; the app's own folders are the app's to read and write.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use craft_font_store::{Caller, Error as StoreError};
use reissbrett_text::fontfile::{Embedding, EmbeddingRights, embedding_rights, read_faces};
use serde_json::{Value, json};

use super::download::{downloads_allowed, index, store, store_dir};
use crate::cmd::CommandSpec;
use crate::file_access::{self, app_owned};
use crate::params::{num, req_string, string};
use crate::{EngineError, Result, Session, bad, spec};

/// The most font files one `font.add` takes from a folder.
pub const MAX_ADD_FILES: usize = 200;
/// The most files of one family whose licence flags are read for [`info`].
const MAX_INFO_FILES: usize = 8;
const FONT_EXTENSIONS: [&str; 4] = ["ttf", "otf", "ttc", "otc"];

/// Where a family's faces come from, in the order a family is described by (a family with an
/// own copy and a system one counts as own).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    /// Files the user added ([`add`]), where they are.
    Own,
    /// Files the font store downloaded into the font cache (Google Fonts, Noto).
    Store,
    /// The operating system's or the user's font folders.
    System,
    /// Embedded in the app.
    BuiltIn,
    /// Loaded for this session only (`text.loadFont`): there is no file to manage.
    Session,
}

impl Origin {
    pub fn name(self) -> &'static str {
        match self {
            Self::Own => "own",
            Self::Store => "store",
            Self::System => "system",
            Self::BuiltIn => "built-in",
            Self::Session => "session",
        }
    }

    /// [`remove`] deletes the files from here.
    pub fn removable(self) -> bool {
        self == Self::Store
    }

    /// [`forget`] can take the files from here off the list.
    pub fn forgettable(self) -> bool {
        self == Self::Own
    }
}

fn origins(files: &reissbrett_text::FamilyFiles, store: Option<&Path>) -> Vec<Origin> {
    let mut found = BTreeSet::new();
    for f in &files.files {
        found.insert(if reissbrett_text::userfonts::is_user_font(f) {
            Origin::Own
        } else if store.is_some_and(|s| f.starts_with(s)) {
            Origin::Store
        } else {
            Origin::System
        });
    }
    if files.built_in {
        found.insert(Origin::BuiltIn);
    }
    if files.session {
        found.insert(Origin::Session);
    }
    found.into_iter().collect()
}

/// An installed family.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub family: String,
    pub origins: Vec<Origin>,
    /// The font store source it was downloaded from (`Google Fonts`, `Noto`), for a store font.
    pub store_source: Option<String>,
    /// `OFL`, `APACHE2` or `UFL`, for a store font.
    pub license: Option<String>,
    /// The files and folders the user added that hold the family's files ([`forget`] takes one off).
    pub user_paths: Vec<PathBuf>,
}

impl Installed {
    /// Whether [`remove`] deletes the family's downloaded files from the font cache.
    pub fn removable(&self) -> bool {
        self.origins.iter().any(|o| o.removable())
    }

    /// Whether the family has files the user added, which [`forget`] stops using.
    pub fn forgettable(&self) -> bool {
        !self.user_paths.is_empty()
    }
}

/// The installed families with `query` in their name (any case), sorted by name, each with where
/// it comes from. The installed fonts are indexed in the background on the desktop: ask once
/// `reissbrett_text::installed_fonts_known` is true, or the system's fonts are missing.
pub fn installed(query: &str) -> Vec<Installed> {
    let q = query.trim().to_lowercase();
    let store_dir = store_dir();
    let in_store = store(Caller::Agent).map(|s| s.installed()).unwrap_or_default();
    reissbrett_text::family_origins()
        .into_iter()
        .filter(|(family, _)| family.to_lowercase().contains(&q))
        .map(|(family, files)| {
            let mut found = origins(&files, store_dir.as_deref());
            // What the font folders hold may not be scanned yet (or at all, with system fonts
            // opted out): the store's manifest says it too.
            let record = in_store.iter().find(|r| r.family.eq_ignore_ascii_case(&family));
            if record.is_some() && !found.contains(&Origin::Store) {
                found.push(Origin::Store);
            }
            found.sort();
            let mut user_paths: Vec<PathBuf> = files.files.iter().filter_map(|f| reissbrett_text::userfonts::user_entry_of(f)).collect();
            user_paths.sort();
            user_paths.dedup();
            let store_source = record.and_then(|r| index().source(&r.source)).map(|s| s.name.clone());
            Installed { license: record.map(|r| r.license.clone()), store_source, origins: found, user_paths, family }
        })
        .collect()
}

/// A family of the font store's index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub family: String,
    /// `Google Fonts`, `Noto`, or a source the user added.
    pub source: String,
    pub categories: Vec<String>,
    pub license: String,
    pub files: usize,
    /// What downloading all its files takes.
    pub bytes: u64,
    /// A family of this name is installed (from anywhere).
    pub installed: bool,
}

/// The font store's families with `query` in their name (any case), sorted by name, at most
/// `limit` of them, and how many match in all. No request: it reads the index the app has.
pub fn search(query: &str, limit: usize) -> (usize, Vec<Found>) {
    let q = query.trim().to_lowercase();
    let index = index();
    let mut hits: Vec<&craft_font_store::Family> = index.families().iter().filter(|f| f.family.to_lowercase().contains(&q)).collect();
    hits.sort_by_key(|f| (f.family.to_lowercase(), f.source.clone()));
    let total = hits.len();
    let found = hits
        .into_iter()
        .take(limit)
        .map(|f| Found {
            family: f.family.clone(),
            source: index.source_of(f).map(|s| s.name.clone()).unwrap_or_default(),
            categories: f.categories.clone(),
            license: f.license.clone(),
            files: f.files.len(),
            bytes: f.size(),
            installed: reissbrett_text::has_family(&f.family),
        })
        .collect();
    (total, found)
}

/// A font file of an installed family and what its licence allows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileInfo {
    pub name: String,
    pub rights: Option<EmbeddingRights>,
}

/// What the font manager knows about one installed family.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub family: String,
    pub origins: Vec<Origin>,
    pub styles: Vec<String>,
    /// The first files of the family ([`MAX_INFO_FILES`] of them), with their licence flags.
    pub files: Vec<FileInfo>,
    /// Whether the family has more files than [`Info::files`] lists.
    pub more_files: bool,
    /// The strictest embedding rights of the files and faces read; `None` when none could be read.
    pub rights: Option<EmbeddingRights>,
    /// `OFL`, `APACHE2` or `UFL`, for a store font.
    pub license: Option<String>,
}

/// The licence flags of the faces of font file `bytes` that belong to `family`.
fn rights_of(bytes: &[u8], family: &str) -> Option<EmbeddingRights> {
    read_faces(bytes)
        .into_iter()
        .filter(|f| f.family.eq_ignore_ascii_case(family))
        .filter_map(|f| embedding_rights(bytes, f.index))
        .reduce(EmbeddingRights::strictest)
}

/// Describe the installed `family`: where it comes from, its styles, its files and what its
/// licence flags say about embedding it in exports.
pub fn info(family: &str) -> Result<Info> {
    const CMD: &str = "font.info";
    let family = family.trim();
    if !reissbrett_text::has_family(family) {
        return Err(bad(CMD, format!("{family} isn't installed")));
    }
    let files = reissbrett_text::family_files(family);
    let listed = installed(family).into_iter().find(|i| i.family.eq_ignore_ascii_case(family));
    let mut out = Vec::new();
    // The files are the app's own listing of installed fonts, not paths a command was given.
    for path in files.files.iter().take(MAX_INFO_FILES) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let rights = app_owned(|| file_access::read_capped(path, reissbrett_text::fontdb::MAX_FONT_FILE)).ok().and_then(|b| rights_of(&b, family));
        out.push(FileInfo { name, rights });
    }
    let mut rights = out.iter().filter_map(|f| f.rights).reduce(EmbeddingRights::strictest);
    if files.files.is_empty() {
        // A built-in or session family has no file: its face holds the bytes.
        rights = reissbrett_text::find_face(family, "Regular").and_then(|f| embedding_rights(f.bytes.data(), f.index));
    }
    Ok(Info {
        origins: listed.as_ref().map(|i| i.origins.clone()).unwrap_or_default(),
        styles: reissbrett_text::family_styles(family),
        more_files: files.files.len() > out.len(),
        files: out,
        rights,
        license: listed.and_then(|i| i.license),
        family: family.to_string(),
    })
}

/// What embedding says in words, for a person.
pub fn embedding_note(rights: &EmbeddingRights) -> &'static str {
    match rights.embedding {
        Embedding::Restricted => "The font's licence flags forbid embedding it: a PDF or SVG export that carries its glyphs may break the licence.",
        Embedding::PreviewPrint => "The font's licence allows embedding it to view and print only, not to edit with it.",
        _ if rights.bitmap_only => "The font's licence allows embedding only bitmaps of its glyphs.",
        _ if rights.no_subsetting => "The font's licence allows embedding the whole font only, not a subset of its glyphs.",
        Embedding::Allowed => "The font's licence flags allow embedding it.",
        Embedding::Unflagged => "The font has no licence flags: nothing in the file forbids embedding it.",
    }
}

fn rights_json(rights: Option<EmbeddingRights>) -> Value {
    match rights {
        Some(r) => {
            json!({"embedding": r.embedding.name(), "fsType": r.fs_type, "noSubsetting": r.no_subsetting, "bitmapOnly": r.bitmap_only, "note": embedding_note(&r)})
        }
        None => Value::Null,
    }
}

fn names(origins: &[Origin]) -> Vec<&'static str> {
    origins.iter().map(|o| o.name()).collect()
}

/// Settles where the app's own folders are before its list of the user's fonts is written
/// (tests have folders of their own, see [`store_dir`]).
fn app_folders() {
    let _ = store_dir();
}

fn font_extension(path: &Path) -> bool {
    path.extension().and_then(std::ffi::OsStr::to_str).is_some_and(|e| FONT_EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// What [`add`] did with one file.
#[derive(Clone, Debug, PartialEq)]
pub enum Added {
    /// Listed as the user's own font (where it is): its file name, its families and licence flags.
    New { file: String, families: Vec<String>, rights: Option<EmbeddingRights> },
    /// The file was listed already, or is in a listed folder.
    Unchanged { file: String, families: Vec<String> },
    /// Not used, and why.
    Skipped { file: String, why: String },
}

/// The result of [`add`].
#[derive(Clone, Debug, PartialEq)]
pub struct AddResult {
    pub files: Vec<Added>,
    /// The families the added and the unchanged files have.
    pub families: Vec<String>,
}

fn dedup_families(files: &[Added]) -> Vec<String> {
    let mut families: Vec<String> = Vec::new();
    for f in files {
        if let Added::New { families: fam, .. } | Added::Unchanged { families: fam, .. } = f {
            for name in fam {
                if !families.iter().any(|x| x.eq_ignore_ascii_case(name)) {
                    families.push(name.clone());
                }
            }
        }
    }
    families
}

/// Use font file `path`, or the font files of folder `path` (the folder's subfolders too, as the
/// scan reads them; the result lists the folder's own files, at most [`MAX_ADD_FILES`]), as the
/// user's own fonts: the file or folder is listed where it is, not copied, and the font scan reads
/// it. The files are read like any command's: inside the automation roots, when there are some.
pub fn add(path: &str) -> Result<AddResult> {
    const CMD: &str = "font.add";
    let from = std::path::absolute(path).map_err(|e| bad(CMD, format!("{path}: {e}")))?;
    let folder = file_access::is_dir(&from);
    let candidates: Vec<PathBuf> = if folder {
        let mut v: Vec<PathBuf> = file_access::read_dir(&from)?.into_iter().filter(|p| font_extension(p)).collect();
        v.sort();
        v.truncate(MAX_ADD_FILES);
        v
    } else {
        vec![from.clone()]
    };
    let mut files = Vec::new();
    let mut new_files: Vec<PathBuf> = Vec::new();
    for source in candidates {
        let name = file_name(&source);
        let skip = |why: &str| Added::Skipped { file: name.clone(), why: why.to_string() };
        if !font_extension(&source) {
            files.push(skip("not a .ttf, .otf, .ttc or .otc file"));
            continue;
        }
        if name.starts_with('.') {
            files.push(skip("hidden files aren't added"));
            continue;
        }
        let bytes = match file_access::read_capped(&source, reissbrett_text::fontdb::MAX_FONT_FILE) {
            Ok(b) => b,
            // A file named by the caller is an error; one found in a folder is skipped.
            Err(e) if folder => {
                files.push(skip(&e.to_string()));
                continue;
            }
            Err(e) => return Err(e),
        };
        let faces = read_faces(&bytes);
        if faces.is_empty() {
            files.push(skip("not a usable font file"));
            continue;
        }
        let mut families: Vec<String> = Vec::new();
        for f in &faces {
            if !families.contains(&f.family) {
                families.push(f.family.clone());
            }
        }
        if reissbrett_text::userfonts::is_user_font(&source) {
            files.push(Added::Unchanged { file: name, families });
        } else {
            let rights = faces.iter().filter_map(|f| embedding_rights(&bytes, f.index)).reduce(EmbeddingRights::strictest);
            files.push(Added::New { file: name, families, rights });
            new_files.push(source);
        }
    }
    let families = dedup_families(&files);
    if families.is_empty() {
        let why = files.iter().find_map(|f| if let Added::Skipped { why, .. } = f { Some(why.clone()) } else { None });
        return Err(bad(CMD, why.unwrap_or_else(|| format!("{path} has no .ttf, .otf, .ttc or .otc files"))));
    }
    // Only the app's own list is written, never the user's folder.
    app_folders();
    let listed = reissbrett_text::userfonts::add_user_font_path(&from).map_err(|e| EngineError::Other(format!("{CMD}: {e}")))?;
    if listed || !new_files.is_empty() {
        reissbrett_text::rescan_system_fonts();
        // The scan is off (system fonts opted out): the fonts still work in this session.
        if families.iter().any(|f| !reissbrett_text::has_family(f)) {
            for path in new_files {
                if let Ok(bytes) = file_access::read_capped(&path, reissbrett_text::fontdb::MAX_FONT_FILE) {
                    reissbrett_text::load_font_bytes(bytes);
                }
            }
        }
    }
    Ok(AddResult { files, families })
}

/// What [`forget`] took off the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Forgotten {
    /// The families whose files were only the user's: they are gone from the font lists.
    pub families: Vec<String>,
}

/// Stop using the font file or folder `path` that [`add`] listed. The file or folder itself stays
/// where it is: nothing the user owns is deleted. A family that is installed otherwise stays.
pub fn forget(path: &str) -> Result<Forgotten> {
    const CMD: &str = "font.forget";
    let from = std::path::absolute(path).map_err(|e| bad(CMD, format!("{path}: {e}")))?;
    let listed = reissbrett_text::userfonts::user_font_paths();
    if !listed.contains(&from) {
        let known = listed.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ");
        return Err(bad(CMD, format!("{path} wasn't added with font.add (added: {})", if known.is_empty() { "nothing".into() } else { known })));
    }
    let held: Vec<(String, Vec<PathBuf>)> = reissbrett_text::family_origins()
        .into_iter()
        .map(|(family, files)| (family, files.files.into_iter().filter(|f| f.starts_with(&from)).collect::<Vec<_>>()))
        .filter(|(_, files)| !files.is_empty())
        .collect();
    app_folders();
    reissbrett_text::userfonts::remove_user_font_path(&from).map_err(|e| EngineError::Other(format!("{CMD}: {e}")))?;
    let paths: Vec<PathBuf> = held.iter().flat_map(|(_, files)| files.clone()).collect();
    reissbrett_text::forget_font_files(&paths);
    reissbrett_text::rescan_system_fonts();
    let families = held.into_iter().map(|(family, _)| family).filter(|f| !reissbrett_text::has_family(f)).collect();
    Ok(Forgotten { families })
}

/// What [`remove`] took away.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Removed {
    /// The families that are gone: the one asked for, and any other the same files held.
    pub families: Vec<String>,
    pub files: usize,
}

/// Remove an installed family the font store downloaded: its files leave the font cache. The user's
/// own fonts are only listed, never deleted ([`forget`]); a system or built-in font isn't the
/// app's to remove.
pub fn remove(family: &str) -> Result<Removed> {
    const CMD: &str = "font.remove";
    let family = family.trim();
    let store = store(Caller::Agent);
    let records: Vec<_> = store.iter().flat_map(|s| s.installed()).filter(|r| r.family.eq_ignore_ascii_case(family)).collect::<Vec<_>>();
    let mut gone: Vec<PathBuf> = Vec::new();
    let mut families: Vec<String> = Vec::new();
    for record in &records {
        let Some(store) = &store else { break };
        let dir = store.dir().join(&record.dir);
        let paths: Vec<PathBuf> = record.files.iter().map(|f| dir.join(&f.name)).collect();
        store.remove_family(&record.source, &record.family).map_err(|e| match e {
            StoreError::NotAllowed => EngineError::Disabled(
                CMD.into(),
                format!("{} has copies in the system's font folder; the user removes it in the font manager that made it available", record.family),
            ),
            e => EngineError::Other(e.to_string()),
        })?;
        gone.extend(paths);
        families.push(record.family.clone());
    }
    if gone.is_empty() {
        let own = installed(family).into_iter().find(|f| f.family.eq_ignore_ascii_case(family)).is_some_and(|f| f.forgettable());
        return Err(if own {
            bad(
                CMD,
                format!("{family} was added with font.add: its files are the user's own, and font.forget stops using them without deleting them"),
            )
        } else if reissbrett_text::has_family(family) {
            bad(CMD, format!("{family} is a system or built-in font: only fonts the font store downloaded are removed here"))
        } else {
            bad(CMD, format!("{family} isn't installed"))
        });
    }
    reissbrett_text::forget_font_files(&gone);
    reissbrett_text::rescan_system_fonts();
    Ok(Removed { families, files: gone.len() })
}

fn installed_cmd(_: &mut Session, p: &Value) -> Result<Value> {
    let query = string(p, "query").unwrap_or_default();
    let from = string(p, "source");
    let mut list = installed(&query);
    if let Some(from) = from.as_deref() {
        list.retain(|f| f.origins.iter().any(|o| o.name() == from));
    }
    let families: Vec<Value> = list
        .iter()
        .map(|f| {
            json!({
                "family": f.family, "sources": names(&f.origins), "removable": f.removable(), "forgettable": f.forgettable(),
                "paths": f.user_paths.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>(), "storeSource": f.store_source, "license": f.license,
            })
        })
        .collect();
    Ok(json!({"count": families.len(), "indexing": !reissbrett_text::installed_fonts_known(), "families": families}))
}

fn search_cmd(_: &mut Session, p: &Value) -> Result<Value> {
    let query = string(p, "query").unwrap_or_default();
    let limit = num(p, "limit").map_or(50, |n| n.clamp(1.0, 500.0) as usize);
    let (total, found) = search(&query, limit);
    let families: Vec<Value> = found
        .iter()
        .map(|f| {
            json!({"family": f.family, "source": f.source, "categories": f.categories, "license": f.license, "files": f.files, "bytes": f.bytes, "installed": f.installed})
        })
        .collect();
    Ok(json!({"total": total, "families": families, "downloadsAllowed": downloads_allowed()}))
}

fn info_cmd(_: &mut Session, p: &Value) -> Result<Value> {
    let i = info(&req_string("font.info", p, "family")?)?;
    let files: Vec<Value> = i.files.iter().map(|f| json!({"file": f.name, "licence": rights_json(f.rights)})).collect();
    Ok(json!({
        "family": i.family, "sources": names(&i.origins), "styles": i.styles, "files": files, "moreFiles": i.more_files,
        "embedding": rights_json(i.rights), "license": i.license,
    }))
}

fn add_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    let r = add(&req_string("font.add", p, "path")?)?;
    let refitted = crate::fonts::refit_open(s, None, Some(&r.families));
    let files: Vec<Value> = r
        .files
        .iter()
        .map(|f| match f {
            Added::New { file, families, rights } => json!({"file": file, "state": "added", "families": families, "licence": rights_json(*rights)}),
            Added::Unchanged { file, families } => json!({"file": file, "state": "unchanged", "families": families}),
            Added::Skipped { file, why } => json!({"file": file, "state": "skipped", "reason": why}),
        })
        .collect();
    Ok(json!({"families": r.families, "files": files, "refitted": refitted}))
}

fn forget_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    let r = forget(&req_string("font.forget", p, "path")?)?;
    let refitted = crate::fonts::refit_open(s, None, Some(&r.families));
    Ok(json!({"forgotten": r.families, "refitted": refitted}))
}

fn remove_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    let r = remove(&req_string("font.remove", p, "family")?)?;
    // Auto-sizing text measured in the family now measures in the font it falls back to.
    let refitted = crate::fonts::refit_open(s, None, Some(&r.families));
    Ok(json!({"removed": r.families, "files": r.files, "refitted": refitted}))
}

/// The font manager's commands.
pub fn specs() -> Vec<CommandSpec> {
    vec![
        spec!(
            "font.installed",
            "Installed fonts",
            "{query? (in the name), source? (own|store|system|built-in|session)}  the installed font families and where each comes from; `removable` ones were downloaded by the font store (font.remove), `forgettable` ones were added with font.add (font.forget, with their `paths`) → {count, indexing (the system's fonts are still being indexed), families: [{family, sources, removable, forgettable, paths, storeSource?, license?}]}",
            false,
            installed_cmd
        ),
        spec!(
            "font.search",
            "Search font store",
            "{query? (in the name), limit? (default 50, at most 500)}  the font store's families (Google Fonts, Noto, sources the user added), from the index the app has: no request → {total, families: [{family, source, categories, license, files, bytes, installed}], downloadsAllowed}; font.download fetches one",
            false,
            search_cmd
        ),
        spec!(
            "font.info",
            "Font info",
            "{family}  an installed family's origin, styles and files, and what its licence flags (OS/2 fsType) allow about embedding it in PDF and SVG exports → {family, sources, styles, files: [{file, licence}], moreFiles, embedding: {embedding: allowed|preview-print|restricted|unflagged, fsType, noSubsetting, bitmapOnly, note}, license?}",
            false,
            info_cmd
        ),
        spec!(
            "font.add",
            "Add font file",
            "{path}  uses a font file (.ttf, .otf, .ttc, .otc), or the font files of a folder (and its subfolders), as the user's own fonts, where they are: nothing is copied. The path is kept in a list and the font scan reads it, so the families are in every font list, in this session and the next ones; the open document's auto-sizing text in those families fits them (text.refit). A file outside the automation roots is refused. A restricted embedding licence is reported in each file's `licence` → {families, files: [{file, state: added|unchanged|skipped, families?, licence?, reason?}], refitted: [ids]}",
            true,
            add_cmd
        ),
        spec!(
            "font.forget",
            "Stop using added fonts",
            "{path}  takes a font file or folder that font.add listed off the list, as it was given to font.add (font.installed shows `paths`). The file or folder stays where it is: nothing of the user's is deleted. A family that is installed otherwise stays; text in one that is gone falls back to another font → {forgotten: [families gone], refitted: [ids]}",
            true,
            forget_cmd
        ),
        spec!(
            "font.remove",
            "Remove font",
            "{family}  deletes the files of a family the font store downloaded from the font cache (Reißbrett's folder in the system's cache folder; downloading it again is font.download), and text in it falls back to another font (undo doesn't bring the files back). Fonts added with font.add are the user's own: font.forget stops using them. System and built-in fonts are refused → {removed: [families], files, refitted: [ids]}",
            true,
            remove_cmd
        ),
    ]
}

#[cfg(test)]
#[path = "manager_tests.rs"]
mod tests;
