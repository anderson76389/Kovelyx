//! The entry in the applications menu of a Linux desktop. The desktop knows a window by its `app_id`, and
//! takes the name and the icon of the app from the entry of that name: without one it shows the id and a
//! cogwheel. Nothing installs this build, so it writes the entry itself, for its user only.
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

const ICON: &[u8] = include_bytes!("../assets/app_icons/app_icon_original_transparent.png");

/// The entry follows the folder of the app, and is not offered after that is deleted.
pub(crate) fn install(id: &str) {
    // A build from the source tree is not the user's own copy.
    if cfg!(debug_assertions) {
        return;
    }
    let of = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let home = of("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| Some(PathBuf::from(of("HOME")?).join(".local/share")));
    let shared = of("XDG_DATA_DIRS").unwrap_or("/usr/local/share:/usr/share".into());
    let packaged = std::env::split_paths(&shared).any(|dir| entry(&dir, id).exists());
    let (Some(home), Ok(program), false) = (home, std::env::current_exe(), packaged) else {
        return;
    };
    let program = started(program, of("APPDIR"), of("APPIMAGE"));
    if let Err(error) = write(&home, id, &program) {
        log::warn!("no entry in the applications menu: {error}");
    }
}

/// What starts this copy again. An AppImage runs from a folder that is gone once it ends.
fn started(program: PathBuf, folder: Option<OsString>, image: Option<OsString>) -> PathBuf {
    let image = image.map(PathBuf::from).filter(|image| image.is_absolute());
    let folder = folder.map(PathBuf::from).filter(|folder| folder.is_absolute());
    let inside = folder.is_some_and(|folder| program.starts_with(folder));
    image.filter(|_| inside).unwrap_or(program)
}

fn entry(data: &Path, id: &str) -> PathBuf {
    data.join("applications").join(format!("{id}.desktop"))
}

fn write(data: &Path, id: &str, program: &Path) -> std::io::Result<()> {
    let icon = data.join("icons/hicolor/256x256/apps").join(format!("{id}.png"));
    let (Some(icon_path), Some(program)) = (icon.to_str(), program.to_str()) else {
        return Ok(());
    };
    // A line of its own could say anything.
    if [icon_path, program]
        .iter()
        .any(|path| path.contains(char::is_control))
    {
        return Ok(());
    }
    put(&icon, ICON)?;
    put(&entry(data, id), text(id, program, icon_path).as_bytes())
}

/// Leaves alone what is already right: the desktop looks at the folder again after every change.
fn put(file: &Path, content: &[u8]) -> std::io::Result<()> {
    if std::fs::read(file).is_ok_and(|old| old == content) {
        return Ok(());
    }
    let folder = file.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(folder)?;
    let mut new = tempfile::NamedTempFile::new_in(folder)?;
    std::io::Write::write_all(&mut new, content)?;
    let read = std::os::unix::fs::PermissionsExt::from_mode(0o644);
    new.as_file().set_permissions(read)?;
    new.persist(file)?;
    Ok(())
}

fn text(id: &str, program: &str, icon: &str) -> String {
    let string = |value: &str| value.replace('\\', "\\\\");
    // Quoted as the Exec key wants it, and then as every value.
    let mut quoted = String::new();
    for c in program.chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            quoted.push('\\');
        }
        quoted.push(c);
        if c == '%' {
            quoted.push(c);
        }
    }
    format!(
        "[Desktop Entry]\nType=Application\nName=Kovelyx-Essai\nComment=Browse and play media\n\
         Exec=\"{}\" %u\nTryExec={}\nIcon={}\nStartupWMClass={id}\nTerminal=false\n\
         Categories=AudioVideo;Video;Player;\n",
        string(&quoted),
        string(program),
        string(icon),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_appimage_is_started_by_its_own_file() {
        let inside = PathBuf::from("/tmp/.mount_abc/usr/lib/kovelyx-essai/kovelyx-essai");
        let folder = OsString::from("/tmp/.mount_abc");
        let image = OsString::from("/home/a/Nuvio.AppImage");
        let both = started(inside.clone(), Some(folder.clone()), Some(image.clone()));
        assert_eq!(both, Path::new("/home/a/Nuvio.AppImage"));
        // Another program that is an AppImage started this one.
        let installed = PathBuf::from("/usr/lib/kovelyx-essai/kovelyx-essai");
        let other = started(installed.clone(), Some(folder.clone()), Some(image));
        assert_eq!(other, installed);
        assert_eq!(started(inside.clone(), Some(folder), None), inside);
    }

    #[test]
    fn the_entry_starts_this_copy_and_is_written_once() {
        let data = tempfile::tempdir().unwrap();
        let program = Path::new("/a folder/100% $x/nuvio-gpui");
        write(data.path(), "an.Id", program).unwrap();
        let file = entry(data.path(), "an.Id");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(
            text.contains("\nExec=\"/a folder/100%% \\\\$x/nuvio-gpui\" %u\n"),
            "{text}"
        );
        assert!(
            text.contains("\nTryExec=/a folder/100% $x/nuvio-gpui\n"),
            "{text}"
        );
        assert!(text.contains("\nName=Kovelyx-Essai\n"));
        let icon = text.lines().find_map(|line| line.strip_prefix("Icon=")).unwrap();
        assert_eq!(std::fs::read(icon).unwrap(), ICON);
        let written = std::fs::metadata(&file).unwrap().modified().unwrap();
        write(data.path(), "an.Id", program).unwrap();
        assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), written);
        write(data.path(), "an.Id", Path::new("/a\nName=b")).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    }
}
