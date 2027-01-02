//! The photos of the Weather card: compiled into the program, one for each kind of weather, and
//! served at fixed paths. Where each one comes from is in `sky/SOURCES.md`.

/// A photo and the exact path it is served at.
type Photo = (&'static str, &'static [u8]);

/// Every photo, all in WebP.
pub const PHOTOS: [Photo; 9] = [
    ("/sky/sun.webp", include_bytes!("../sky/sun.webp")),
    (
        "/sky/sun-cloud.webp",
        include_bytes!("../sky/sun-cloud.webp"),
    ),
    ("/sky/cloud.webp", include_bytes!("../sky/cloud.webp")),
    ("/sky/fog.webp", include_bytes!("../sky/fog.webp")),
    ("/sky/rain.webp", include_bytes!("../sky/rain.webp")),
    ("/sky/storm.webp", include_bytes!("../sky/storm.webp")),
    ("/sky/snow.webp", include_bytes!("../sky/snow.webp")),
    ("/sky/moon.webp", include_bytes!("../sky/moon.webp")),
    (
        "/sky/moon-cloud.webp",
        include_bytes!("../sky/moon-cloud.webp"),
    ),
];

/// The photo served at exactly this path.
pub fn photo(path: &str) -> Option<&'static [u8]> {
    let found = PHOTOS.iter().find(|(name, _)| *name == path);
    found.map(|(_, bytes)| *bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_photos_are_small_webp_files_the_page_names_and_the_sources_list() {
        let page = std::str::from_utf8(crate::INDEX_HTML).unwrap();
        let sources = include_str!("../sky/SOURCES.md");
        for (path, bytes) in PHOTOS {
            assert!(
                bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP",
                "{path}"
            );
            assert!(bytes.len() < 100 * 1024, "{path}");
            let name = path.strip_prefix("/sky/").unwrap();
            let kind = name.strip_suffix(".webp").unwrap();
            assert!(page.contains(&format!("photo: '{kind}'")), "{path}");
            assert!(sources.contains(&format!("`{name}`")), "{path}");
        }
        assert_eq!(page.matches("photo: '").count(), PHOTOS.len());
    }

    #[test]
    fn only_the_exact_paths_have_a_photo() {
        assert!(photo("/sky/rain.webp").is_some());
        for path in [
            "/sky/",
            "/sky/Rain.webp",
            "/sky/rain",
            "/sky/../sky/rain.webp",
        ] {
            assert!(photo(path).is_none(), "{path}");
        }
    }
}
