use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use base64::Engine as _;
use objc2::AnyThread as _;
use objc2::rc::Retained;
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage, NSWorkspace};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};
use objc2_uniform_type_identifiers::UTType;
use raiden_core::protected::{inside, same_place};

const SIZE: f64 = 64.0;
const ANY_ITEM: &str = raiden_core::files::ANY_ITEM;
const ANY_FOLDER: &str = "public.folder";
const ICLOUD_DRIVE: &str = "/System/Library/PrivateFrameworks/CloudDocs.framework/PlugIns/com.apple.CloudDocs.iCloudDriveFileProvider.appex/Contents/Resources/AppIcon.icns";

static CACHE: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

#[derive(Debug, PartialEq, Eq)]
enum Drawn<'a> {
    File(&'a str),
    Extension(&'a str),
    Kind(&'a str),
    System(&'static str),
}

fn drawn<'a>(key: &'a str, withheld: &[PathBuf]) -> Drawn<'a> {
    if let Some(extension) = key.strip_prefix('.') {
        return Drawn::Extension(extension);
    }
    if !key.starts_with('/') {
        return Drawn::Kind(key);
    }
    let path = Path::new(key);
    let name = key.rsplit('/').next().unwrap_or(key);
    if withheld.iter().any(|folder| same_place(path, folder)) {
        return special_folder(name);
    }
    if !withheld.iter().any(|folder| inside(path, folder)) {
        return Drawn::File(key);
    }
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => {
            Drawn::Extension(extension)
        }
        _ => Drawn::Kind(ANY_ITEM),
    }
}

fn special_folder(name: &str) -> Drawn<'static> {
    match name {
        "Desktop" => Drawn::Kind("com.apple.desktop-folder"),
        "Documents" => Drawn::Kind("com.apple.documents-folder"),
        "Downloads" => Drawn::Kind("com.apple.downloads-folder"),
        "com~apple~CloudDocs" => Drawn::System(ICLOUD_DRIVE),
        _ => Drawn::Kind(ANY_FOLDER),
    }
}

fn image(drawn: &Drawn<'_>) -> Option<Retained<NSImage>> {
    let workspace = NSWorkspace::sharedWorkspace();
    let kind = match drawn {
        Drawn::File(path) => {
            raiden_core::reads::item(Path::new(path));
            return Some(workspace.iconForFile(&NSString::from_str(path)));
        }
        Drawn::Extension(extension) => {
            UTType::typeWithFilenameExtension(&NSString::from_str(extension))
        }
        Drawn::Kind(kind) => UTType::typeWithIdentifier(&NSString::from_str(kind)),
        Drawn::System(path) => {
            let picture =
                NSImage::initWithContentsOfFile(NSImage::alloc(), &NSString::from_str(path));
            if picture.is_some() {
                return picture;
            }
            UTType::typeWithIdentifier(&NSString::from_str(ANY_FOLDER))
        }
    };
    let kind = kind.or_else(|| UTType::typeWithIdentifier(&NSString::from_str(ANY_ITEM)))?;
    Some(workspace.iconForContentType(&kind))
}

fn render(drawn: &Drawn<'_>) -> Option<String> {
    objc2::rc::autoreleasepool(|_| render_in_pool(drawn))
}

fn render_in_pool(drawn: &Drawn<'_>) -> Option<String> {
    let image = image(drawn)?;
    let mut rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(SIZE, SIZE));
    let picture = unsafe { image.CGImageForProposedRect_context_hints(&raw mut rect, None, None) }?;
    let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &picture);
    let png = unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(png.to_vec());
    Some(format!("data:image/png;base64,{encoded}"))
}

fn cached(key: &str) -> Option<String> {
    CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()?
        .get(key)
        .cloned()
}

pub fn data_url(key: &str, withheld: &[PathBuf]) -> Option<String> {
    let drawn = drawn(key, withheld);
    let key = match drawn {
        Drawn::File(path) => path.to_owned(),
        Drawn::Extension(extension) => format!(".{}", extension.to_lowercase()),
        Drawn::Kind(kind) => kind.to_owned(),
        Drawn::System(path) => (*path).to_owned(),
    };
    if let Some(url) = cached(&key) {
        return Some(url);
    }
    let url = render(&drawn)?;
    CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .insert(key, url.clone());
    Some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_inside_a_withheld_folder_is_drawn_from_its_name_and_never_from_the_disk() {
        let withheld = [PathBuf::from("/Users/me/Desktop")];
        assert_eq!(
            drawn("/Users/me/Desktop/Invoice.PDF", &withheld),
            Drawn::Extension("PDF")
        );
        assert_eq!(
            drawn("/Users/me/Desktop/Old stuff", &withheld),
            Drawn::Kind(ANY_ITEM)
        );
        assert_eq!(
            drawn("/Users/me/Desktop copy", &withheld),
            Drawn::File("/Users/me/Desktop copy")
        );
        assert_eq!(
            drawn("/Users/me/Desktop copy/a", &withheld),
            Drawn::File("/Users/me/Desktop copy/a")
        );
        assert_eq!(
            drawn("/Users/me/desktop/Invoice.PDF", &withheld),
            Drawn::Extension("PDF")
        );
        assert_ne!(
            drawn("/Users/me/DESKTOP", &withheld),
            Drawn::File("/Users/me/DESKTOP")
        );
    }

    #[test]
    fn a_withheld_folder_itself_gets_the_systems_icon_for_its_kind_without_a_look_inside() {
        let home = "/Users/me";
        let withheld: Vec<PathBuf> = raiden_core::protected::withheld(home, None, false);
        let drive = raiden_core::files::icloud_drive(home);
        for (path, kind) in [
            ("/Users/me/Desktop", "com.apple.desktop-folder"),
            ("/Users/me/Documents", "com.apple.documents-folder"),
            ("/Users/me/Downloads", "com.apple.downloads-folder"),
        ] {
            assert_eq!(drawn(path, &withheld), Drawn::Kind(kind), "{path}");
        }
        assert_eq!(drawn(&drive, &withheld), Drawn::System(ICLOUD_DRIVE));
        let document = data_url(ANY_ITEM, &[]);
        assert!(render(&Drawn::System(ICLOUD_DRIVE)).is_some_and(|drive| Some(drive) != document));
        let plain = data_url(ANY_FOLDER, &[]);
        assert!(plain.is_some());
        for kind in [
            "com.apple.desktop-folder",
            "com.apple.documents-folder",
            "com.apple.downloads-folder",
        ] {
            assert_ne!(data_url(kind, &[]), plain, "{kind} draws a plain folder");
        }
    }

    #[test]
    fn kinds_and_extensions_are_drawn_without_a_file() {
        assert_eq!(drawn(".md", &[]), Drawn::Extension("md"));
        assert_eq!(drawn("public.folder", &[]), Drawn::Kind("public.folder"));
        assert!(data_url("public.folder", &[]).is_some());
        assert!(data_url(".pdf", &[]).is_some());
        assert!(data_url("com.example.nothing-like-this", &[]).is_some());
    }
}
