//! The names and the destinations the person types in Commander mode's dialogs
//! (DESIGN.md: Copy and Move, New folder). The engine opens paths with `\\?\`,
//! which turns off Windows' own trimming and its reserved names, so the dialogs
//! apply those rules here, as File Explorer does: each name loses its trailing
//! dots and spaces, and a device name such as `CON` is refused. Only the text
//! decides, so a dialog closes at once.

use super::panel::{expand, join, last_name};
use gozler_core::winpath::{absolute, parent_of};
use gozler_fileops::Destination;
use std::path::{Path, PathBuf};

/// The longest name Windows takes, in UTF-16 units.
pub(crate) const LONGEST_NAME: usize = 255;

/// Why a typed name or path cannot be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// A name holds a character that no name can hold.
    Characters,
    /// A name is one that Windows keeps for a device, such as `CON` or
    /// `nul.txt`.
    Reserved(String),
}

/// Whether a name may hold `c`, as New folder's box and Rename's check it while the
/// person types.
pub(crate) fn allowed_in_name(c: char) -> bool {
    !c.is_control() && !matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
}

/// The name without the trailing dots and spaces that Windows drops; empty
/// when nothing else is left, so New folder's Create stays disabled.
pub(crate) fn trimmed(name: &str) -> &str {
    name.trim_end_matches(['.', ' '])
}

/// The name typed for a new folder or a renamed entry, trimmed.
pub(crate) fn entry_name(typed: &str) -> Result<String, Refusal> {
    if !typed.chars().all(allowed_in_name) {
        return Err(Refusal::Characters);
    }
    let name = trimmed(typed);
    refuse_reserved(name)?;
    Ok(name.to_owned())
}

/// Where Copy to folder… or Move to folder… writes, from the box's text:
/// environment variables expanded and a relative path joined to `folder`,
/// the active panel's, as in the path box. `other` is the other panel's
/// folder that the box opened with, a real path that ends in `\`, or empty.
/// A text that starts with it expands, trims and checks only what follows,
/// so a folder named `%USERNAME%` or `Work.` stays so. `one` is the name of
/// the one entry it acts on, or `None` for several. `None` for an empty
/// text.
///
/// A text that ends in `\` or `/`, or any text for several entries, names a
/// folder. For one entry, a path that ends in the entry's own name, case
/// and trailing dots included, as `F6` fills the box, names the folder that
/// holds it, so a folder of the same name there is merged and not entered;
/// any other path is decided by the engine, which knows whether it is a
/// folder.
pub(crate) fn destination(
    typed: &str,
    folder: &str,
    other: &str,
    one: Option<&str>,
    var: impl Fn(&str) -> Option<String>,
) -> Result<Option<Destination>, Refusal> {
    let typed = unquoted(typed.trim());
    if typed.is_empty() {
        return Ok(None);
    }
    let (real, rest) = match typed.strip_prefix(other) {
        Some(rest) if !other.is_empty() => (other, expand(rest, var)),
        _ => ("", expand(typed, var)),
    };
    let expanded = format!("{real}{rest}");
    // `absolute` drops the trailing separator, which decides the result.
    let into = expanded.ends_with(['\\', '/']);
    let named = expanded.rsplit(['\\', '/']).next().unwrap_or_default();
    let rest = if real.is_empty() {
        checked(&rest)?
    } else {
        names(&rest)?
    };
    let path = absolute(&format!("{real}{rest}"), folder);
    Ok(Some(match one {
        _ if into => Destination::Folder(path.into()),
        None => Destination::Folder(path.into()),
        Some(own) if named == own || trimmed(named) == own => {
            Destination::Folder(PathBuf::from(parent_of(&path)))
        }
        Some(_) => Destination::Typed(path.into()),
    }))
}

/// What the box shows for `destination`: the folder, ending in `\`, and the
/// one entry's name in it, empty when the entries keep theirs.
/// [`destination`] reads the two as the same place again.
pub(crate) fn parts(destination: &Destination) -> (String, String) {
    let text = |path: &Path| path.to_string_lossy().into_owned();
    let path = match destination {
        Destination::Folder(folder) => join(&text(folder), ""),
        Destination::Typed(path) => text(path),
        Destination::Named { folder, name } => join(&text(folder), &name.to_string_lossy()),
    };
    if path.ends_with('\\') {
        return (path, String::new());
    }
    (join(&parent_of(&path), ""), last_name(&path).to_owned())
}

/// `text` without the double quotes around it, as Copy path and File
/// Explorer's Copy as path write them.
pub(crate) fn unquoted(text: &str) -> &str {
    (text.strip_prefix('"'))
        .and_then(|text| text.strip_suffix('"'))
        .unwrap_or(text)
}

/// `path` as [`names`] gives it; a drive such as `D:` may start it.
fn checked(path: &str) -> Result<String, Refusal> {
    let drive = match path.as_bytes() {
        [letter, b':', ..] if letter.is_ascii_alphabetic() => 2,
        _ => 0,
    };
    let (drive, rest) = path.split_at(drive);
    Ok(drive.to_owned() + &names(rest)?)
}

/// `path` with each name trimmed, after it was checked: a name that only
/// dots and spaces made is dropped, as an empty one is.
fn names(path: &str) -> Result<String, Refusal> {
    let mut out = String::new();
    for (index, name) in path.split(['\\', '/']).enumerate() {
        if index > 0 {
            out.push('\\');
        }
        if name == "." || name == ".." {
            out.push_str(name);
            continue;
        }
        if !name.chars().all(allowed_in_name) {
            return Err(Refusal::Characters);
        }
        let name = trimmed(name);
        refuse_reserved(name)?;
        out.push_str(name);
    }
    Ok(out)
}

/// Refuses a device name, also with an extension, such as `nul.txt`.
fn refuse_reserved(name: &str) -> Result<(), Refusal> {
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let stem = stem.to_ascii_uppercase();
    let port = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"));
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || port.is_some_and(|port| {
            let mut digits = port.chars();
            matches!(digits.next(), Some('1'..='9' | '¹' | '²' | '³')) && digits.next().is_none()
        });
    match reserved {
        true => Err(Refusal::Reserved(name.to_owned())),
        false => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(typed: &str, one: Option<&str>) -> Result<Option<Destination>, Refusal> {
        opened_with(r"D:\%BACKUP%\", typed, one)
    }

    /// The box opened with the folder `other` and holds `typed` now.
    fn opened_with(
        other: &str,
        typed: &str,
        one: Option<&str>,
    ) -> Result<Option<Destination>, Refusal> {
        destination(typed, r"C:\Work", other, one, |name| {
            (name == "BACKUP").then(|| r"D:\Backup".to_owned())
        })
    }

    /// The engine opens `\\?\` paths, which keep a trailing dot and open a
    /// device for `CON`, so a name Windows would change or refuse must be
    /// changed or refused before it reaches the engine.
    #[test]
    fn a_name_is_trimmed_and_a_device_or_a_character_is_refused() {
        assert_eq!(entry_name("Photos. . "), Ok("Photos".to_owned()));
        assert_eq!(
            entry_name("Nul.txt"),
            Err(Refusal::Reserved("Nul.txt".to_owned()))
        );
        assert_eq!(entry_name("COM10"), Ok("COM10".to_owned()));
        assert_eq!(entry_name("a?b"), Err(Refusal::Characters));
        assert_eq!(
            resolve(r"D:\Backup\lpt1\x", None),
            Err(Refusal::Reserved("lpt1".to_owned()))
        );
        assert_eq!(resolve(r"D:\Back|up\", None), Err(Refusal::Characters));
    }

    /// `F6` fills the box with the other folder and the entry's name: left
    /// as it is, the entry goes into that folder, merged with a folder of
    /// its name there, not into that folder (DESIGN.md: Copy and Move). Any
    /// other name, also one that differs only in case, is the engine's to
    /// decide, and a trailing `\` names a folder that `absolute` would
    /// otherwise turn into a new name.
    #[test]
    fn the_dialog_decides_what_its_text_alone_decides() {
        let folder = |path: &str| Some(Destination::Folder(path.into()));
        assert_eq!(
            resolve(r"D:\Backup\Photos", Some("Photos")),
            Ok(folder(r"D:\Backup"))
        );
        assert_eq!(
            resolve(r"D:\Backup\photos", Some("Photos")),
            Ok(Some(Destination::Typed(r"D:\Backup\photos".into())))
        );
        assert_eq!(
            resolve(r"%BACKUP%\2026\", Some("report.pdf")),
            Ok(folder(r"D:\Backup\2026"))
        );
        assert_eq!(
            resolve(r"D:\Backup\2026", None),
            Ok(folder(r"D:\Backup\2026"))
        );
        assert_eq!(
            resolve("report-old.pdf. ", Some("report.pdf")),
            Ok(Some(Destination::Typed(r"C:\Work\report-old.pdf".into())))
        );
        assert_eq!(resolve("  ", Some("report.pdf")), Ok(None));
    }

    /// The box opens with the other panel's folder, a real path, which a
    /// folder named `%BACKUP%` or `foo.` keeps, and `F6` on `notes.` with the
    /// box left as it opened moves `notes.` there, not renamed to `notes`
    /// (#111). The quotes that Copy path puts around a path are not part of
    /// its last name.
    #[test]
    fn the_folder_and_the_name_the_box_opens_with_are_kept() {
        let folder = |path: &str| Some(Destination::Folder(path.into()));
        assert_eq!(
            resolve(r"D:\%BACKUP%\notes.", Some("notes.")),
            Ok(folder(r"D:\%BACKUP%"))
        );
        assert_eq!(resolve(r"D:\%BACKUP%\", None), Ok(folder(r"D:\%BACKUP%")));
        assert_eq!(
            opened_with(r"D:\foo.\", r"D:\foo.\", None),
            Ok(folder(r"D:\foo."))
        );
        assert_eq!(
            resolve(r#""E:\My photos\notes.""#, Some("notes.")),
            Ok(folder(r"E:\My photos"))
        );
    }

    /// Edit opens with the place that a waiting copy goes to. Saved as it is,
    /// a folder read as a name would put the copy beside that folder, and a
    /// name read as a folder would put it inside a new one.
    #[test]
    fn an_edited_destination_saved_as_it_opened_stays_the_same() {
        let goes_to = |destination: Destination| {
            let (folder, name) = parts(&destination);
            let typed = format!("{folder}{name}");
            opened_with(&folder, &typed, Some("report.pdf"))
        };
        let folder = |path: &str| Destination::Folder(path.into());
        for kept in [r"D:\", r"D:\Backup", r"D:\%BACKUP%", r"\\nas\films\2026"] {
            assert_eq!(goes_to(folder(kept)), Ok(Some(folder(kept))));
        }
        let named = Destination::Named {
            folder: r"D:\Backup".into(),
            name: "old.txt".into(),
        };
        assert_eq!(
            goes_to(named),
            Ok(Some(Destination::Typed(r"D:\Backup\old.txt".into())))
        );
    }
}
