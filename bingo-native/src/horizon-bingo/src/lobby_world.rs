//! The lobby world: the original's saved world "Bingo Lobby", unpacked by `tools/prepare_assets.py` into
//! `<assets>/lobby_world/` (its level.dat, the `bingo` datapack and the lobby dimension's regions). The BINGO! button
//! makes `saves/<folder>` from it when there is no such save, so Horizon can then be asked to open it. A dedicated
//! server's world gets the lobby's parts it does not have yet only when an operator turns Lobby Mode on
//! (`turn_on_lobby_mode`). `is_lobby_world` says whether a save is a lobby world.
use crate::title_button::lobby_folder_ok;
use std::fs;
use std::path::Path;

/// The lobby's dimension folder in a save, and in the template (the saved chunks of the lobby).
const DIMENSION_DIR: &str = "dimensions/bingo/lobby";
/// The `bingo` datapack's folder in a save, and in the template.
const DATAPACK_DIR: &str = "datapacks/bingo";
/// The lobby's dimension file in the datapack, relative to the datapack folder. The engine opens the lobby as a runtime
/// level named `bingo:lobby`, and a datapack dimension of that id would refuse it (`ReservedId`). The dimension type and
/// the biome stay: the saved chunks use them.
const LOBBY_DIMENSION_IN_DATAPACK: &str = "data/bingo/dimension/lobby.json";

/// The file that says a world was made a lobby world on purpose: by the BINGO! button's install or by `/bingo lobby
/// confirm`. Earlier builds of this port copied the lobby's two folders into every world they opened, so the folders alone
/// do not tell a lobby world from an ordinary one.
const LOBBY_MARKER: &str = "horizon-mod-data/bingo/lobby-mode";
/// The name in the template's `level.dat`. A save keeps it, so it tells a save the BINGO! button made before the marker
/// existed.
const TEMPLATE_LEVEL_NAME: &str = "\u{a7}a[BINGO]\u{a7}f New World";
/// The most bytes of `level.dat` that are read, packed and unpacked.
const LEVEL_DAT_MAX: u64 = 4 << 20;
const LEVEL_DAT_UNPACKED_MAX: usize = 32 << 20;

/// Whether the save `world` is a lobby world, whose vanilla dimensions a game may reset. True only when it holds the
/// lobby's dimension and its datapack, as folders of its own, and was made a lobby world on purpose: the marker file, or
/// the template's name in `level.dat`. Anything missing, unreadable or linked is false. Nothing is written.
pub fn is_lobby_world(world: &Path) -> bool {
    let is_folder = |part: &str| fs::symlink_metadata(world.join(part)).is_ok_and(|meta| meta.is_dir());
    if !is_folder(DIMENSION_DIR) || !is_folder(DATAPACK_DIR) {
        return false;
    }
    let marked = fs::symlink_metadata(world.join(LOBBY_MARKER)).is_ok_and(|meta| meta.is_file());
    marked || level_name(world).as_deref() == Some(TEMPLATE_LEVEL_NAME)
}

/// The `LevelName` in a save's `level.dat`.
fn level_name(world: &Path) -> Option<String> {
    let file = world.join("level.dat");
    if fs::metadata(&file).ok()?.len() > LEVEL_DAT_MAX {
        return None;
    }
    let data = crate::inflate::gunzip(&fs::read(&file).ok()?, LEVEL_DAT_UNPACKED_MAX)?;
    // A string tag: its type, the length of its name, the name, then the length of the value and the value.
    let tag = b"\x08\x00\x09LevelName";
    let at = data.windows(tag.len()).position(|window| window == tag)? + tag.len();
    let length = usize::from(u16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?]));
    String::from_utf8(data.get(at + 2..at + 2 + length)?.to_vec()).ok()
}

/// Makes the save `world` a lobby world (`/bingo lobby confirm`): the lobby's parts it lacks are copied, then the marker is
/// written. The marker comes last, so a failure on the way leaves an ordinary world. It applies at the next server start.
pub fn turn_on_lobby_mode(template: &Path, world: &Path) -> Result<WorldParts, String> {
    let parts = install_into_world(template, world)?;
    if parts.dimension == Part::Missing || parts.datapack == Part::Missing {
        return Err(format!("{}: the lobby world is not in the mod's assets", template.display()));
    }
    write_marker(world)?;
    Ok(parts)
}

fn write_marker(world: &Path) -> Result<(), String> {
    let marker = world.join(LOBBY_MARKER);
    let folder = marker.parent().unwrap_or(world);
    fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    fs::write(&marker, "This world is in Lobby Mode: each game resets it.\n").map_err(|e| format!("{}: {e}", marker.display()))
}

/// What `install` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Install {
    /// `saves/<folder>` was made from the template.
    Created,
    /// `saves/<folder>` is there already and needs nothing: nothing is touched.
    Exists,
    /// `saves/<folder>` is there already from before the lobby became a runtime level: its datapack's lobby dimension
    /// file (`LOBBY_DIMENSION_IN_SAVE`) was removed, and nothing else in the save was changed.
    Repaired,
    /// The template is not there (assets prepared without the original's jar's lobby): nothing is made.
    NoTemplate,
}

/// What one part of the lobby did in a world (`install_into_world`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The part was copied from the template.
    Copied,
    /// The world has the part already: nothing is touched.
    Kept,
    /// The template has no such part: nothing is made.
    Missing,
}

/// The lobby's two parts in a world: its dimension (the saved chunks) and the datapack (the dimension type, the biome and
/// `pack.mcmeta`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorldParts {
    pub dimension: Part,
    pub datapack: Part,
}

/// Copies the template folder `template` to `saves/<folder>` unless that exists. The copy is made beside it under a
/// temporary name and renamed, so a game never sees half a save. Links in the template are refused, the session lock
/// is not copied, and a bad folder name is an error. A save that exists is left alone, except that its lobby dimension
/// file is removed when it has one (`repair_save`).
pub fn install(template: &Path, saves: &Path, folder: &str) -> Result<Install, String> {
    if !lobby_folder_ok(folder) {
        return Err(format!("{folder:?} is not a plain folder name"));
    }
    let target = saves.join(folder);
    if fs::symlink_metadata(&target).is_ok() {
        return repair_save(&target);
    }
    if !template.join("level.dat").is_file() {
        return Ok(Install::NoTemplate);
    }
    fs::create_dir_all(saves).map_err(|e| format!("{}: {e}", saves.display()))?;
    copy_part(template, &target, |save| {
        remove_file_if_present(&save.join(LOBBY_DIMENSION_IN_SAVE))?;
        write_marker(save)
    })?;
    Ok(Install::Created)
}

/// Gives the save `world` (a server's world folder) the lobby's parts it does not have: `dimensions/bingo/lobby` and
/// `datapacks/bingo` from the template, the datapack without the lobby's dimension file. A part the world has is never
/// overwritten, and a part the template lacks is not made. The template is never changed.
pub fn install_into_world(template: &Path, world: &Path) -> Result<WorldParts, String> {
    let dimension = copy_part(&template.join(DIMENSION_DIR), &world.join(DIMENSION_DIR), |_| Ok(()))?;
    let datapack = copy_part(&template.join(DATAPACK_DIR), &world.join(DATAPACK_DIR), |copy| {
        remove_file_if_present(&copy.join(LOBBY_DIMENSION_IN_DATAPACK))
    })?;
    Ok(WorldParts { dimension, datapack })
}

/// The lobby's dimension file relative to a save (its datapack's file).
const LOBBY_DIMENSION_IN_SAVE: &str = "datapacks/bingo/data/bingo/dimension/lobby.json";

/// Removes the lobby's dimension file from the save `save`, when it has one. Only that file is removed: each folder on
/// its way is checked as it is, and a link on the way or the file itself is refused with an error, never followed. A
/// save that is not a folder, or lacks a folder on the way or the file, is `Exists` and untouched.
fn repair_save(save: &Path) -> Result<Install, String> {
    match fs::symlink_metadata(save) {
        Ok(meta) if meta.is_dir() => {}
        _ => return Ok(Install::Exists),
    }
    let parts: Vec<&str> = LOBBY_DIMENSION_IN_SAVE.split('/').collect();
    let mut at = save.to_path_buf();
    for (index, part) in parts.iter().enumerate() {
        at.push(part);
        let meta = match fs::symlink_metadata(&at) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Install::Exists),
            Err(e) => return Err(format!("{}: {e}", at.display())),
        };
        if meta.file_type().is_symlink() {
            return Err(format!("{}: a link in a save; it is not followed", at.display()));
        }
        let last = index + 1 == parts.len();
        if last {
            if !meta.is_file() {
                return Ok(Install::Exists);
            }
        } else if !meta.is_dir() {
            return Ok(Install::Exists);
        }
    }
    remove_file_if_present(&at)?;
    Ok(Install::Repaired)
}

/// Copies the folder `from` to `to` when `to` does not exist. The copy is made beside `to` under a temporary name, `after`
/// may change it (the copy only, never `from`), and then it is renamed to `to`, so nothing sees half a copy. A `from`
/// that is not a folder is `Missing`; a `to` that exists in any form is `Kept`.
fn copy_part(from: &Path, to: &Path, after: impl FnOnce(&Path) -> Result<(), String>) -> Result<Part, String> {
    if fs::symlink_metadata(to).is_ok() {
        return Ok(Part::Kept);
    }
    if !from.is_dir() {
        return Ok(Part::Missing);
    }
    let parent = to.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    let name = to.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let temp = parent.join(format!(".{name}.bingo-new"));
    let _ = fs::remove_dir_all(&temp);
    if let Err(e) = copy_tree(from, &temp).and_then(|()| after(&temp)) {
        let _ = fs::remove_dir_all(&temp);
        return Err(e);
    }
    fs::rename(&temp, to).map_err(|e| {
        let _ = fs::remove_dir_all(&temp);
        format!("{}: {e}", to.display())
    })?;
    Ok(Part::Copied)
}

/// Removes the file `file` from a copy. A copy that has none is fine.
fn remove_file_if_present(file: &Path) -> Result<(), String> {
    match fs::remove_file(file) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", file.display())),
    }
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    for entry in fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        if name == "session.lock" {
            continue;
        }
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        let (src, dst) = (entry.path(), to.join(&name));
        if kind.is_symlink() {
            return Err(format!("{}: a link in the lobby template", src.display()));
        } else if kind.is_dir() {
            copy_tree(&src, &dst)?;
        } else {
            fs::copy(&src, &dst).map_err(|e| format!("{}: {e}", src.display()))?;
        }
    }
    Ok(())
}
