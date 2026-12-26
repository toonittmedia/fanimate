//! The asset folders a person chose, as an assistant may see them: list and
//! read, never write, never outside them.
//!
//! A file is named `Folder/path/inside.png`, never by its place on the disk.
//! Every step of a name is checked: no `..`, no drive or stream colons, no
//! hidden files and no links (symbolic links and Windows junctions), and the
//! file's real place must still be inside the chosen folder.

use std::path::{Path, PathBuf};

/// The most entries one listing holds.
pub const MOST: usize = 100;

/// The most files a search looks through.
const MOST_SEARCHED: usize = 5_000;

/// The most folders deep a search goes.
const DEEPEST: usize = 6;

/// The largest file that is read, in bytes.
pub const LARGEST: u64 = 50 * 1024 * 1024;

/// What can be listed and opened.
pub const EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "svg", "fnm"];

/// One line of a listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// `Folder/path/inside.png`; what the other calls take.
    pub id: String,
    pub folder: bool,
    /// Bytes, for a file.
    pub size: u64,
}

/// A listing, and whether more was left out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    pub entries: Vec<Entry>,
    pub more: bool,
}

/// The names the chosen folders go by: their own, numbered when two share one.
pub fn names(folders: &[PathBuf]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(folders.len());
    for folder in folders {
        let base: String = folder
            .file_name()
            .map_or_else(|| "Drive".to_owned(), |n| n.to_string_lossy().into_owned())
            .chars()
            .filter(|c| !matches!(c, '/' | '\\' | ':'))
            .collect();
        let mut name = base.clone();
        let mut n = 1;
        while out.iter().any(|o| o.eq_ignore_ascii_case(&name)) {
            n += 1;
            name = format!("{base} {n}");
        }
        out.push(name);
    }
    out
}

fn hidden(name: &str, meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // hidden or system
        if meta.file_attributes() & 0x6 != 0 {
            return true;
        }
    }
    let _ = meta;
    name.starts_with('.')
}

fn kind_is_offered(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.iter().any(|k| e.eq_ignore_ascii_case(k)))
}

/// Where the file or folder called `id` really is. An error is a sentence.
pub fn resolve(folders: &[PathBuf], id: &str) -> Result<PathBuf, String> {
    let refused = || format!("there is no \"{}\" in the asset folders", short(id));
    let mut parts = id.split('/');
    let first = parts.next().unwrap_or("");
    let at = names(folders)
        .iter()
        .position(|n| n.eq_ignore_ascii_case(first))
        .ok_or_else(refused)?;
    let root = folders[at].canonicalize().map_err(|_| refused())?;
    let mut path = root.clone();
    for part in parts.filter(|p| !p.is_empty()) {
        // a colon or a backslash is part of an ordinary name except on Windows
        let split = cfg!(windows) && part.contains(['\\', ':']);
        if part == "." || part == ".." || split || part.contains('\0') {
            return Err(refused());
        }
        path.push(part);
        // the link itself, not what it points at
        let meta = std::fs::symlink_metadata(&path).map_err(|_| refused())?;
        if meta.file_type().is_symlink() || hidden(part, &meta) {
            return Err(refused());
        }
    }
    let real = path.canonicalize().map_err(|_| refused())?;
    // again with the real names: Windows also answers to a second, short
    // name, which hides the dot a hidden file begins with
    let Ok(below) = real.strip_prefix(&root) else {
        return Err(refused());
    };
    let mut step = root.clone();
    for part in below.components() {
        step.push(part);
        let meta = std::fs::symlink_metadata(&step).map_err(|_| refused())?;
        if hidden(&part.as_os_str().to_string_lossy(), &meta) {
            return Err(refused());
        }
    }
    // a folder, or a file of an offered kind: opening a pipe would never end
    if !real.is_dir() && !(real.is_file() && kind_is_offered(&real.to_string_lossy())) {
        return Err(refused());
    }
    Ok(real)
}

/// The file called `id`, read whole (never more than [`LARGEST`]).
pub fn read(folders: &[PathBuf], id: &str) -> Result<(PathBuf, Vec<u8>), String> {
    use std::io::Read;
    let path = resolve(folders, id)?;
    let mut bytes = Vec::new();
    let file =
        std::fs::File::open(&path).map_err(|e| format!("\"{}\" could not be opened: {e}", short(id)))?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(format!("\"{}\" is not a file", short(id)));
    }
    file.take(LARGEST + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("\"{}\" could not be read: {e}", short(id)))?;
    if bytes.len() as u64 > LARGEST {
        return Err(format!("\"{}\" is larger than 50 MB", short(id)));
    }
    Ok((path, bytes))
}

fn short(id: &str) -> String {
    id.chars().take(120).collect()
}

/// What is in `path` (the chosen folders when none), or what below it has
/// `query` in its name.
pub fn list(folders: &[PathBuf], path: Option<&str>, query: Option<&str>) -> Result<Listing, String> {
    let query = query.map(str::to_lowercase).filter(|q| !q.is_empty());
    let path = path.map(|p| p.trim_end_matches('/')).filter(|p| !p.is_empty());
    let mut out = Listing::default();
    let starts: Vec<(String, PathBuf)> = match path {
        Some(path) => vec![(path.to_owned(), resolve(folders, path)?)],
        None if query.is_none() => {
            out.entries = names(folders)
                .into_iter()
                .map(|id| Entry {
                    id,
                    folder: true,
                    size: 0,
                })
                .collect();
            return Ok(out);
        }
        None => names(folders)
            .into_iter()
            .filter_map(|n| resolve(folders, &n).ok().map(|p| (n, p)))
            .collect(),
    };
    let mut seen = 0;
    let mut todo: Vec<(String, PathBuf, usize)> = starts.into_iter().map(|(i, p)| (i, p, 0)).collect();
    while let Some((id, dir, depth)) = todo.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut found: Vec<_> = read.flatten().collect();
        found.sort_by_key(|e| e.file_name().to_string_lossy().to_lowercase());
        let mut below = Vec::new();
        for entry in found {
            seen += 1;
            if seen > MOST_SEARCHED {
                out.more = true;
                return Ok(out);
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(meta) = entry.path().symlink_metadata() else {
                continue;
            };
            if meta.file_type().is_symlink() || hidden(&name, &meta) {
                continue;
            }
            let folder = meta.is_dir();
            if !folder && !kind_is_offered(&name) {
                continue;
            }
            let id = format!("{id}/{name}");
            if folder && query.is_some() && depth < DEEPEST {
                below.push((id.clone(), entry.path(), depth + 1));
            }
            if query.as_ref().is_none_or(|q| name.to_lowercase().contains(q)) {
                if out.entries.len() == MOST {
                    out.more = true;
                    return Ok(out);
                }
                out.entries.push(Entry {
                    id,
                    folder,
                    size: if folder { 0 } else { meta.len() },
                });
            }
        }
        todo.extend(below.into_iter().rev());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fanimate-assets-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Props/trees")).unwrap();
        std::fs::create_dir_all(dir.join("outside")).unwrap();
        for (file, text) in [
            ("Props/ball.png", "p"),
            ("Props/notes.txt", "secret"),
            ("Props/.hidden.png", "h"),
            ("Props/trees/oak.svg", "<svg/>"),
            ("outside/private.png", "x"),
        ] {
            std::fs::write(dir.join(file), text).unwrap();
        }
        dir
    }

    fn ids(listing: &Listing) -> Vec<&str> {
        listing.entries.iter().map(|e| e.id.as_str()).collect()
    }

    #[test]
    fn only_offered_files_inside_the_folder_are_listed_and_read() {
        let dir = tree("list");
        let folders = [dir.join("Props")];
        assert_eq!(ids(&list(&folders, None, None).unwrap()), ["Props"]);
        assert_eq!(
            ids(&list(&folders, Some("Props"), None).unwrap()),
            ["Props/ball.png", "Props/trees"]
        );
        assert_eq!(
            ids(&list(&folders, None, Some("OAK")).unwrap()),
            ["Props/trees/oak.svg"]
        );
        assert_eq!(read(&folders, "Props/trees/oak.svg").unwrap().1, b"<svg/>");
        for bad in [
            "Props/../outside/private.png",
            "Props/trees/../../outside/private.png",
            "Props/..\\outside\\private.png",
            "Props/C:/Windows/win.ini",
            "outside/private.png",
            "/etc/passwd",
            "Props/notes.txt",
            "Props/.hidden.png",
            "Props/ball.png:stream",
            "",
        ] {
            assert!(read(&folders, bad).is_err(), "{bad}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_link_out_of_the_folder_is_not_followed() {
        let dir = tree("link");
        let folders = [dir.join("Props")];
        let link = dir.join("Props").join("away");
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.join("outside"), &link).unwrap();
        // a junction needs no special right on Windows, unlike a symbolic link
        #[cfg(windows)]
        assert!(
            std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&link)
                .arg(dir.join("outside"))
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap()
                .success()
        );
        assert!(read(&folders, "Props/away/private.png").is_err());
        assert!(list(&folders, Some("Props/away"), None).is_err());
        assert!(!ids(&list(&folders, Some("Props"), None).unwrap()).contains(&"Props/away"));
        assert!(list(&folders, None, Some("private")).unwrap().entries.is_empty());
        // removing the junction itself, never what it points at
        #[cfg(windows)]
        std::fs::remove_dir(&link).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Windows gives a dot file a second, short name with no dot.
    #[cfg(windows)]
    #[test]
    fn a_hidden_file_is_not_reached_by_its_short_name() {
        let dir = tree("short");
        std::fs::create_dir_all(dir.join("Props/.private")).unwrap();
        std::fs::write(dir.join("Props/.private/key.png"), "k").unwrap();
        let folders = [dir.join("Props")];
        for short in ["Props/HIDDEN~1.PNG", "Props/PRIVAT~1/key.png"] {
            // only on a drive that makes short names
            let on_disk = dir.join(short);
            if on_disk.exists() {
                assert!(read(&folders, short).is_err(), "{short}");
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_pipe_is_not_a_file_to_open_and_a_colon_is_a_name() {
        let dir = tree("pipe");
        let folders = [dir.join("Props")];
        let pipe = std::process::Command::new("mkfifo")
            .arg(dir.join("Props/pipe"))
            .status();
        assert!(pipe.unwrap().success());
        assert!(resolve(&folders, "Props/pipe").is_err());
        std::fs::write(dir.join("Props/walk 1:2.png"), "w").unwrap();
        assert!(read(&folders, "Props/walk 1:2.png").is_ok());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn folders_with_one_name_are_told_apart() {
        let two = [PathBuf::from("/a/Props"), PathBuf::from("/b/Props")];
        assert_eq!(names(&two), ["Props", "Props 2"]);
    }
}
