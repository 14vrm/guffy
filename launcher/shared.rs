// Compile the runtime's exact INI reader and writer into the native launcher.
#![allow(dead_code)]
extern crate self as victory_game;
#[path = "../crates/victory-hle/src/settings/file.rs"]
mod file;
#[path = "../crates/victory-game/src/settings.rs"]
mod settings;
use settings::SETTINGS;
use std::{
    ffi::{CStr, CString, c_char},
    fs,
    io::{self, Write},
    path::Path,
};

fn read(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(s) if s.contains('\0') => Err(io::Error::other("Unexpected NUL")),
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
fn exchange(path: &Path, delta: &str) -> io::Result<String> {
    let before = read(path)?;
    let mut file = file::File::parse(before.as_deref().unwrap_or(""));
    if delta.is_empty() {
        let mut out = String::new();
        for entry in file.entries() {
            if let Some(s) = SETTINGS.iter().find(|s| s.key == entry.key)
                && let Some(index) = s.parse_choice(entry.value)
            {
                let v = index.map_or("default", |i| s.choices[i].text);
                out.push_str(&format!("{}={v}\n", s.key));
            }
        }
        return Ok(out);
    }
    if before.is_none() {
        file = file::File::parse(&file::default_text());
    }
    for line in delta.lines() {
        let (key, value) = line.split_once('=').ok_or(io::ErrorKind::InvalidInput)?;
        let s = SETTINGS
            .iter()
            .find(|s| s.key == key && !s.at_launch() && s.parse_choice(value).is_some())
            .ok_or(io::ErrorKind::InvalidInput)?;
        file.set(key, value, s.page);
    }
    fs::create_dir_all(path.parent().unwrap())?;
    if path.is_symlink() {
        return Err(io::Error::other("Symlink"));
    }
    let tmp = path.with_extension(format!("ini.new.{}", std::process::id()));
    let mut out = fs::File::create_new(&tmp)?;
    let result = (|| {
        out.write_all(file.text().as_bytes())?;
        out.sync_all()?;
        if read(path)? != before {
            return Err(io::Error::other("Settings changed"));
        }
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result.map(|_| String::new())
}

// SAFETY: the launcher passes two live NUL-terminated strings. It releases
// the returned allocation once via guffy_free, including for an empty result.
#[unsafe(no_mangle)]
unsafe extern "C" fn guffy_settings(path: *const c_char, delta: *const c_char) -> *mut c_char {
    let get = |p| unsafe { CStr::from_ptr(p) }.to_str().ok();
    let result = (|| exchange(Path::new(get(path)?), get(delta)?).ok())();
    result
        .and_then(|s| CString::new(s).ok())
        .map_or(std::ptr::null_mut(), CString::into_raw)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn guffy_free(p: *mut c_char) {
    drop(unsafe { CString::from_raw(p) })
}

#[cfg(test)]
mod sync_tests {
    use super::*;
    #[test]
    fn edits_round_trip_between_the_launcher_and_f10() {
        let dir = std::env::temp_dir().join(format!("guffy-ini-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("settings.ini");
        exchange(&path, "texture_quality=high\nupscaler=xess").unwrap();
        let mut f10 = file::File::parse(&read(&path).unwrap().unwrap());
        f10.set("texture_quality", "low", settings::Page::Untested);
        fs::write(&path, format!("; preserved\n{}other = test\n", f10.text())).unwrap();
        exchange(&path, "grass_lod=0.8\nupscaler=default").unwrap();
        let state = exchange(&path, "").unwrap();
        assert!(state.contains("texture_quality=low\n"));
        assert!(state.contains("upscaler=default\n"));
        assert!(state.contains("grass_lod=0.8\n"));
        let text = read(&path).unwrap().unwrap();
        assert!(text.starts_with("; preserved"));
        assert!(text.contains("other = test"));
        assert!(exchange(&path, "texture_quality=invalid").is_err());
        assert_eq!(read(&path).unwrap().unwrap(), text);
        fs::remove_dir_all(dir).unwrap();
    }
}
