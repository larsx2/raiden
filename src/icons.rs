use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use base64::Engine as _;
use objc2::AnyThread as _;
use objc2::rc::Retained;
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage, NSWorkspace};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};
use objc2_uniform_type_identifiers::UTType;

const SIZE: f64 = 64.0;
const ANY_ITEM: &str = "public.item";

static CACHE: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

#[derive(Debug, PartialEq, Eq)]
enum Drawn<'a> {
    File(&'a str),
    Extension(&'a str),
    Kind(&'a str),
}

fn drawn<'a>(key: &'a str, withheld: &[PathBuf]) -> Drawn<'a> {
    if let Some(extension) = key.strip_prefix('.') {
        return Drawn::Extension(extension);
    }
    if !key.starts_with('/') {
        return Drawn::Kind(key);
    }
    let path = Path::new(key);
    let inside = withheld
        .iter()
        .any(|folder| path != folder && path.starts_with(folder));
    if !inside {
        return Drawn::File(key);
    }
    let name = key.rsplit('/').next().unwrap_or(key);
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => {
            Drawn::Extension(extension)
        }
        _ => Drawn::Kind(ANY_ITEM),
    }
}

fn image(drawn: &Drawn<'_>) -> Option<Retained<NSImage>> {
    let workspace = NSWorkspace::sharedWorkspace();
    let kind = match drawn {
        Drawn::File(path) => return Some(workspace.iconForFile(&NSString::from_str(path))),
        Drawn::Extension(extension) => {
            UTType::typeWithFilenameExtension(&NSString::from_str(extension))
        }
        Drawn::Kind(kind) => UTType::typeWithIdentifier(&NSString::from_str(kind)),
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
            drawn("/Users/me/Desktop", &withheld),
            Drawn::File("/Users/me/Desktop")
        );
        assert_eq!(
            drawn("/Users/me/Desktop copy/a", &withheld),
            Drawn::File("/Users/me/Desktop copy/a")
        );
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
