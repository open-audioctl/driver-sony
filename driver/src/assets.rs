//! Safe allowlisted local PNG asset lookup under `$XDG_DATA_HOME/open-audioctl/assets/`.
//!
//! Proprietary or unverified vendor artwork is never bundled into the git repository.
//! Assets are only advertised (`visual.asset_id = Some(...)`) when a valid local PNG
//! (`<= 2 MiB`, canonicalized within the user's assets directory) actually exists.

use std::path::PathBuf;

use open_audioctl_driver_runtime::LocalPngAssetStore;

/// Allowlisted asset identifier for Sony WH-1000XM6.
pub const SONY_WH1000XM6_ASSET_ID: &str = "sony/wh-1000xm6";

const ALLOWLIST: [(&str, &str); 1] = [(SONY_WH1000XM6_ASSET_ID, "sony/wh-1000xm6.png")];

/// Resolve the base directory for optional local user-installed device artwork.
#[must_use]
pub fn default_assets_root() -> Option<PathBuf> {
    open_audioctl_driver_runtime::default_assets_root()
}

/// Build a [`LocalPngAssetStore`] pre-configured with Sony's allowlisted asset IDs.
#[must_use]
pub fn sony_asset_store(root: Option<PathBuf>) -> LocalPngAssetStore {
    LocalPngAssetStore::new(root, ALLOWLIST)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    use open_audioctl_driver_runtime::{MAX_ASSET_BYTES, PNG_MAGIC};

    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "open-audioctl-sony-assets-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn loads_allowlisted_png_and_rejects_missing_unknown_or_invalid_files() {
        let root = temp_dir("valid");
        let store = sony_asset_store(Some(root.clone()));
        assert!(store.get_asset(SONY_WH1000XM6_ASSET_ID).is_none());
        assert!(store.get_asset("../etc/passwd").is_none());
        assert!(store.get_asset("sony/other").is_none());

        let sony_dir = root.join("sony");
        fs::create_dir_all(&sony_dir).expect("sony dir");
        let target = sony_dir.join("wh-1000xm6.png");

        // Non-PNG bytes rejected.
        fs::write(&target, b"not a png").expect("write bad");
        assert!(store.get_asset(SONY_WH1000XM6_ASSET_ID).is_none());

        // Valid PNG bytes accepted.
        let mut png = PNG_MAGIC.to_vec();
        png.extend_from_slice(&[0u8; 32]);
        fs::write(&target, &png).expect("write png");
        let loaded = store
            .get_asset(SONY_WH1000XM6_ASSET_ID)
            .expect("loaded png");
        assert!(store.has_asset(SONY_WH1000XM6_ASSET_ID));
        assert_eq!(loaded.mime_type, "image/png");
        assert_eq!(loaded.bytes, png);

        // Oversized file (> 2 MiB) rejected.
        let mut huge = PNG_MAGIC.to_vec();
        huge.resize(MAX_ASSET_BYTES + 1, 0u8);
        fs::write(&target, &huge).expect("write huge");
        assert!(store.get_asset(SONY_WH1000XM6_ASSET_ID).is_none());

        let _ = fs::remove_dir_all(&root);
    }
}
