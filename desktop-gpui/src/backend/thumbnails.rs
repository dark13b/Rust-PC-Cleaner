use atlas_scanner::cleaners::perceptual::should_skip_media_attrs;
use gpui::RenderImage;
use image::{Frame, ImageReader, Limits, RgbaImage};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::Path;
use std::sync::Arc;

pub const THUMBNAIL_MAX_CACHE: usize = 128;
pub const THUMBNAIL_MAX_INFLIGHT: usize = 4;
pub const THUMBNAIL_MAX_DIM: u32 = 64;
const THUMBNAIL_MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
const THUMBNAIL_MAX_IMAGE_DIM: u32 = 8192;
const THUMBNAIL_MAX_ALLOC_BYTES: u64 = 64 * 1024 * 1024;

pub fn is_supported_image_ext(path: &str) -> bool {
    let lower = path.trim().to_ascii_lowercase();
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    matches!(
        ext,
        "png" | "jpg" | "jpeg" | "bmp" | "gif" | "webp" | "ico" | "tif" | "tiff" | "qoi" | "avif"
    )
}

/// Bounded FIFO thumbnail cache (`<= 128` entries × `<= 64×64×4` bytes = `<= 2.0 MiB` RAM).
#[derive(Default)]
pub struct ThumbnailCache {
    map: HashMap<String, Arc<RenderImage>>,
    order: VecDeque<String>,
    pub inflight: HashSet<String>,
    pub failed: HashSet<String>,
    pub pending: VecDeque<String>,
}

impl ThumbnailCache {
    pub fn get(&self, key: &str) -> Option<Arc<RenderImage>> {
        self.map.get(key).cloned()
    }

    pub fn insert(&mut self, key: String, image: Arc<RenderImage>) {
        if let Some(existing) = self.map.get_mut(&key) {
            *existing = image;
            return;
        }
        while self.order.len() >= THUMBNAIL_MAX_CACHE {
            if let Some(oldest) = self.order.pop_front() {
                self.map.remove(&oldest);
            }
        }
        self.order.push_back(key.clone());
        self.map.insert(key, image);
    }

    pub fn should_request(&self, key: &str) -> bool {
        !self.map.contains_key(key)
            && !self.failed.contains(key)
            && !self.inflight.contains(key)
            && self.inflight.len() < THUMBNAIL_MAX_INFLIGHT
    }

    pub fn enqueue(&mut self, key: String) -> bool {
        if self.map.contains_key(&key)
            || self.failed.contains(&key)
            || self.inflight.contains(&key)
            || self.pending.len() >= THUMBNAIL_MAX_CACHE
            || self.pending.iter().any(|p| p == &key)
        {
            return false;
        }
        self.pending.push_back(key);
        true
    }

    pub fn pop_pending(&mut self) -> Option<String> {
        while let Some(next) = self.pending.pop_front() {
            if !self.map.contains_key(&next)
                && !self.failed.contains(&next)
                && !self.inflight.contains(&next)
            {
                return Some(next);
            }
        }
        None
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.map.len()
    }
}

/// Decodes a local image into a `<= 64×64` BGRA buffer suitable for `gpui::RenderImage`.
/// Rejects reparse points, cloud offline/recall placeholders, non-files, and files > 32 MiB
/// before opening them so OneDrive placeholders are never hydrated.
pub fn decode_thumbnail_bgra(path: &Path) -> Option<RgbaImage> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let len = meta.len();
    if len == 0 || len > THUMBNAIL_MAX_FILE_BYTES {
        return None;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        if should_skip_media_attrs(meta.file_attributes()) {
            return None;
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = should_skip_media_attrs(0);
    }

    let reader = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut reader = reader;
    let mut limits = Limits::default();
    limits.max_image_width = Some(THUMBNAIL_MAX_IMAGE_DIM);
    limits.max_image_height = Some(THUMBNAIL_MAX_IMAGE_DIM);
    limits.max_alloc = Some(THUMBNAIL_MAX_ALLOC_BYTES);
    reader.limits(limits);

    let decoded = reader.decode().ok()?;
    let mut bgra = decoded
        .thumbnail(THUMBNAIL_MAX_DIM, THUMBNAIL_MAX_DIM)
        .into_rgba8();
    // GPUI RenderImage expects premultiplied/byte-order BGRA on Windows/DirectX/Metal.
    for px in bgra.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    Some(bgra)
}

pub fn load_thumbnail_render_image(path: &str) -> Option<Arc<RenderImage>> {
    if !is_supported_image_ext(path) {
        return None;
    }
    let bgra = decode_thumbnail_bgra(Path::new(path))?;
    Some(Arc::new(RenderImage::new([Frame::new(bgra)])))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(tag: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("atlas_thumb_test_{tag}_{nanos}"));
        let _ = fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn decode_thumbnail_downscales_and_swaps_rgba_to_bgra() {
        let dir = unique_temp_dir("decode");
        let png_path = dir.join("sample.png");
        // Pure opaque red (R=255, G=0, B=0, A=255)
        let img = RgbaImage::from_pixel(128, 96, Rgba([255, 0, 0, 255]));
        img.save(&png_path).expect("save sample png");

        let bgra = decode_thumbnail_bgra(&png_path).expect("decode thumbnail");
        assert!(bgra.width() <= THUMBNAIL_MAX_DIM);
        assert!(bgra.height() <= THUMBNAIL_MAX_DIM);
        let p = bgra.get_pixel(0, 0);
        // After RGBA -> BGRA swap, channel 0 is B (0), channel 2 is R (255).
        assert_eq!(p.0, [0, 0, 255, 255]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cloud_placeholder_attrs_are_rejected() {
        const FILE_ATTRIBUTE_OFFLINE: u32 = 0x1000;
        const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        assert!(should_skip_media_attrs(FILE_ATTRIBUTE_OFFLINE));
        assert!(should_skip_media_attrs(
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
        ));
        assert!(should_skip_media_attrs(FILE_ATTRIBUTE_REPARSE_POINT));
        assert!(!should_skip_media_attrs(0x20)); // FILE_ATTRIBUTE_ARCHIVE
    }

    #[test]
    fn corrupt_or_empty_image_returns_none_cleanly() {
        let dir = unique_temp_dir("corrupt");
        let bad = dir.join("bad.png");
        fs::write(&bad, b"not a valid png image payload").unwrap();
        assert!(decode_thumbnail_bgra(&bad).is_none());

        let empty = dir.join("empty.png");
        fs::write(&empty, b"").unwrap();
        assert!(decode_thumbnail_bgra(&empty).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn thumbnail_cache_evicts_fifo_at_max_128_entries() {
        let mut cache = ThumbnailCache::default();
        let make_img = || {
            let buf = RgbaImage::from_pixel(4, 4, Rgba([0, 0, 0, 255]));
            Arc::new(RenderImage::new([Frame::new(buf)]))
        };
        for i in 0..160 {
            cache.insert(format!("k{i}"), make_img());
        }
        assert_eq!(cache.len(), THUMBNAIL_MAX_CACHE);
        assert!(cache.get("k0").is_none());
        assert!(cache.get("k31").is_none());
        assert!(cache.get("k32").is_some());
        assert!(cache.get("k159").is_some());
    }

    #[test]
    fn pending_queue_dedupes_caps_and_drains_fifo_after_inflight_limit() {
        let mut cache = ThumbnailCache::default();
        for i in 0..THUMBNAIL_MAX_INFLIGHT {
            let k = format!("img_{i}.png");
            assert!(cache.should_request(&k));
            cache.inflight.insert(k);
        }
        // Once inflight is full, extra paths queue in FIFO order without duplicates.
        assert!(!cache.should_request("img_4.png"));
        assert!(cache.enqueue("img_4.png".to_string()));
        assert!(!cache.enqueue("img_4.png".to_string()));
        assert!(!cache.enqueue("img_0.png".to_string()));
        assert!(cache.enqueue("img_5.png".to_string()));

        // Cap pending queue at THUMBNAIL_MAX_CACHE.
        for i in 6..(THUMBNAIL_MAX_CACHE + 20) {
            cache.enqueue(format!("img_{i}.png"));
        }
        assert_eq!(cache.pending.len(), THUMBNAIL_MAX_CACHE);

        // Drain skips failed/inflight entries and returns fresh keys in FIFO order.
        cache.failed.insert("img_4.png".to_string());
        assert_eq!(cache.pop_pending().as_deref(), Some("img_5.png"));
        assert_eq!(cache.pop_pending().as_deref(), Some("img_6.png"));
    }
}
