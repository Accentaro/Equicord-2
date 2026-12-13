use std::io;
use std::path::Path;

/// Replaces the file at `path` with `text` so a reader never sees it half written. The text goes to a file
/// next to it named for this process first, then is renamed over it. A failed write or rename removes that
/// file again.
pub fn replace(path: &Path, text: &str) -> io::Result<()> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the path names no file"))?;
    let mut partial = name.to_os_string();
    partial.push(format!(".{}.partial", std::process::id()));
    let partial = path.with_file_name(partial);
    let replaced = std::fs::write(&partial, text).and_then(|()| std::fs::rename(&partial, path));
    if replaced.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    replaced
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_replaced_file_holds_the_new_text_and_leaves_nothing_beside_it() {
        let folder = std::env::temp_dir().join(format!("equicord-replace-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("report.json");
        std::fs::write(&path, "old").unwrap();
        super::replace(&path, "new").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        let names: Vec<_> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["report.json"]);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_failed_rename_leaves_no_partial_file() {
        let folder = std::env::temp_dir().join(format!("equicord-replace-fail-{}", std::process::id()));
        let target = folder.join("taken");
        std::fs::create_dir_all(target.join("inside")).unwrap();
        assert!(super::replace(&target, "new").is_err());
        let names: Vec<_> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["taken"]);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
