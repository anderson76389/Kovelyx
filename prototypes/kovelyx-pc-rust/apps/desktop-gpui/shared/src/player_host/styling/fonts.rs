use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    io::{self, Read, Write},
    path::Path,
    sync::{Mutex, MutexGuard, PoisonError},
};
use tempfile::NamedTempFile;
use uuid::Uuid;

const LIMIT: u64 = 10 * 1024 * 1024;

/// The manifest is read, moved to content ids and rewritten in one step: the settings page and a
/// starting player can ask at the same time.
static MANIFEST: Mutex<()> = Mutex::new(());

fn manifest() -> MutexGuard<'static, ()> {
    MANIFEST.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub(crate) struct Font {
    pub id: String,
    pub name: String,
    #[serde(default, rename = "legacyIds", skip_serializing_if = "Vec::is_empty")]
    pub legacy_ids: Vec<String>,
}

/// Same file, same id on every device: a UUIDv8 built from the file's SHA-256 (`subtitleFontId`).
pub(crate) fn font_id(bytes: &[u8]) -> String {
    let mut hash = [0; 16];
    hash.copy_from_slice(&Sha256::digest(bytes)[..16]);
    hash[6] = (hash[6] & 0x0f) | 0x80;
    hash[8] = (hash[8] & 0x3f) | 0x80;
    format!("custom-{}", Uuid::from_bytes(hash))
}

/// Maps an id saved before ids were derived from the file to the id the same font has now.
pub(crate) fn current_id(root: &Path, id: &str) -> String {
    if !id.starts_with("custom-") {
        return id.to_owned();
    }
    installed(root)
        .ok()
        .and_then(|fonts| {
            fonts
                .into_iter()
                .find(|font| font.legacy_ids.iter().any(|old| old == id))
        })
        .map_or_else(|| id.to_owned(), |font| font.id)
}

pub(crate) fn installed(root: &Path) -> io::Result<Vec<Font>> {
    let _manifest = manifest();
    read_manifest(root)
}

fn read_manifest(root: &Path) -> io::Result<Vec<Font>> {
    let bytes = match fs::read(root.join("fonts.json")) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        result => result?,
    };
    let mut fonts: Vec<Font> = serde_json::from_slice(&bytes)?;
    fonts.retain(|font| {
        font.id
            .strip_prefix("custom-")
            .is_some_and(|id| Uuid::parse_str(id).is_ok_and(|uuid| uuid.to_string() == id))
    });
    let mut fonts = migrate_legacy_ids(root, fonts)?;
    fonts.retain(|font| root.join(&font.id).is_file());
    Ok(fonts)
}

/// Random ids made the synced font choice point to a file missing on every other device.
fn migrate_legacy_ids(root: &Path, fonts: Vec<Font>) -> io::Result<Vec<Font>> {
    // The version nibble: only ids derived from the file are UUIDv8.
    let is_content_id = |id: &str| id.as_bytes().get("custom-".len() + 14) == Some(&b'8');
    if fonts.iter().all(|font| is_content_id(&font.id)) {
        return Ok(fonts);
    }
    let mut migrated = Vec::new();
    let mut seen = HashSet::new();
    for mut font in fonts {
        if !is_content_id(&font.id)
            && let Ok(bytes) = fs::read(root.join(&font.id))
        {
            let id = font_id(&bytes);
            write(root, &id, &bytes)?;
            let _ = fs::remove_file(root.join(&font.id));
            let old = std::mem::replace(&mut font.id, id);
            font.legacy_ids.push(old);
        }
        if seen.insert(font.id.clone()) {
            migrated.push(font);
        }
    }
    write(root, "fonts.json", &serde_json::to_vec(&migrated)?)?;
    Ok(migrated)
}

pub(crate) fn family(bytes: &[u8]) -> io::Result<String> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    if bytes.len() as u64 > LIMIT || !matches!(bytes.get(..4), Some(b"OTTO" | b"\x00\x01\x00\x00")) {
        return Err(invalid());
    }
    let face = ttf_parser::Face::parse(bytes, 0).map_err(|_| invalid())?;
    face.names()
        .into_iter()
        .filter(|name| name.name_id == ttf_parser::name_id::FAMILY)
        .filter_map(|name| name.to_string())
        .find(|name| !name.trim().is_empty() && !name.contains('\0'))
        .ok_or_else(invalid)
}

fn write(root: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let mut file = NamedTempFile::new_in(root)?;
    file.write_all(bytes)?;
    file.persist(root.join(name))?;
    Ok(())
}

pub(crate) fn import(root: &Path, path: &Path) -> io::Result<String> {
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(LIMIT + 1).read_to_end(&mut bytes)?;
    family(&bytes)?;
    fs::create_dir_all(root)?;
    let _manifest = manifest();
    let mut fonts = read_manifest(root)?;
    let id = font_id(&bytes);
    if fonts.iter().any(|font| font.id == id) {
        return Ok(id);
    }
    let name = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .trim()
        .chars()
        .take(80)
        .collect();
    fonts.push(Font {
        id: id.clone(),
        name,
        legacy_ids: Vec::new(),
    });
    write(root, &id, &bytes)?;
    if let Err(error) = write(root, "fonts.json", &serde_json::to_vec(&fonts)?) {
        let _ = fs::remove_file(root.join(&id));
        return Err(error);
    }
    Ok(id)
}

pub(crate) fn remove(root: &Path, id: &str) -> io::Result<()> {
    let _manifest = manifest();
    let mut fonts = read_manifest(root)?;
    if let Some(index) = fonts.iter().position(|font| font.id == id) {
        fonts.remove(index);
        write(root, "fonts.json", &serde_json::to_vec(&fonts)?)?;
        fs::remove_file(root.join(id))?;
    }
    Ok(())
}

// subtitleFontLineHeightEm parser: OS/2 win ascent+descent, else hhea ascender-descender.
#[allow(dead_code)]
pub(super) fn line_height_em(bytes: &[u8]) -> Option<f32> {
    if bytes.len() < 12 {
        return None;
    }
    let uint16 = |offset: usize| -> Option<u16> {
        let value = bytes.get(offset..offset + 2)?;
        Some(u16::from_be_bytes([value[0], value[1]]))
    };
    let int16 = |offset: usize| -> Option<i16> { Some(uint16(offset)? as i16) };
    let uint32 = |offset: usize| -> Option<u32> {
        let value = bytes.get(offset..offset + 4)?;
        Some(u32::from_be_bytes([value[0], value[1], value[2], value[3]]))
    };
    let table = |tag: &[u8; 4], min_length: usize| -> Option<usize> {
        let count = uint16(4)? as usize;
        if 12usize.checked_add(count.checked_mul(16)?)? > bytes.len() {
            return None;
        }
        (0..count).find_map(|index| {
            let record = 12 + index * 16;
            let tag_bytes = bytes.get(record..record + 4)?;
            let start = uint32(record + 8)? as usize;
            (tag_bytes == tag && start.checked_add(min_length)? <= bytes.len()).then_some(start)
        })
    };
    let head = table(b"head", 20)?;
    let units_per_em = uint16(head + 18)?;
    if units_per_em == 0 {
        return None;
    }
    let os2 = table(b"OS/2", 78);
    let win_height = os2
        .and_then(|offset| Some(int16(offset + 74)? as i32 + int16(offset + 76)? as i32))
        .unwrap_or(0);
    let height = if win_height != 0 {
        win_height
    } else {
        let hhea = table(b"hhea", 8)?;
        int16(hhea + 4)? as i32 - int16(hhea + 6)? as i32
    };
    let value = height as f32 / units_per_em as f32;
    (value > 0.0).then_some(value)
}

#[cfg(test)]
mod line_height_tests {
    use super::line_height_em;

    fn font_with_tables(tables: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
        let count = tables.len() as u16;
        let mut bytes = vec![0u8; 12];
        bytes[4..6].copy_from_slice(&count.to_be_bytes());
        let mut offset = 12 + tables.len() * 16;
        for (tag, data) in tables {
            bytes.extend_from_slice(tag);
            bytes.extend_from_slice(&0u32.to_be_bytes());
            bytes.extend_from_slice(&(offset as u32).to_be_bytes());
            bytes.extend_from_slice(&(data.len() as u32).to_be_bytes());
            offset += data.len();
        }
        for (_, data) in tables {
            bytes.extend_from_slice(data);
        }
        bytes
    }

    #[test]
    fn line_height_prefers_os2_win_metrics_and_falls_back_to_hhea() {
        let mut head = vec![0u8; 54];
        head[18..20].copy_from_slice(&1000u16.to_be_bytes());
        let mut os2 = vec![0u8; 78];
        os2[74..76].copy_from_slice(&800i16.to_be_bytes());
        os2[76..78].copy_from_slice(&200i16.to_be_bytes());
        let bytes = font_with_tables(&[(*b"head", head.clone()), (*b"OS/2", os2)]);
        assert_eq!(line_height_em(&bytes), Some(1.0));

        let mut hhea = vec![0u8; 36];
        hhea[4..6].copy_from_slice(&900i16.to_be_bytes());
        hhea[6..8].copy_from_slice(&(-300i16).to_be_bytes());
        let no_os2 = font_with_tables(&[(*b"head", head), (*b"hhea", hhea)]);
        assert_eq!(line_height_em(&no_os2), Some(1.2));
        assert_eq!(line_height_em(b"short"), None);
    }
}
