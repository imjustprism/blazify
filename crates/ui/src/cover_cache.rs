//! A bounded cache of decoded covers, so scrolling a long list does not keep
//! every cover it passed in memory.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use gpui::{App, ImageCache, ImageCacheError, ImageCacheItem, RenderImage, Resource, Window};

/// How many decoded covers stay in memory. A 64 px cover is 16 KiB decoded,
/// and the screen shows well under a hundred at once.
const MAX_DECODED_COVERS: usize = 400;

/// Decoded covers, the least recently drawn dropped first once there are
/// more than [`MAX_DECODED_COVERS`].
#[derive(Default)]
pub(crate) struct CoverCache {
    /// Each cover and the draw it was last used in.
    items: HashMap<Resource, (ImageCacheItem, u64)>,
    /// The covers by the draw they were last used in, oldest first.
    by_use: BTreeMap<u64, Resource>,
    /// The number of loads so far, which orders the uses.
    uses: u64,
}

impl CoverCache {
    /// Drops the least recently used covers until the cache is within its bound.
    fn evict(&mut self, window: &mut Window, cx: &mut App) {
        while self.items.len() > MAX_DECODED_COVERS {
            let Some((_, oldest)) = self.by_use.pop_first() else {
                return;
            };
            if let Some((item, _)) = self.items.remove(&oldest)
                && let Some(Ok(image)) = item.get()
            {
                cx.drop_image(image, Some(window));
            }
        }
    }
}

impl ImageCache for CoverCache {
    fn load(
        &mut self,
        resource: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        self.uses = self.uses.wrapping_add(1);
        let now = self.uses;
        let result = if let Some((item, last_use)) = self.items.get_mut(resource) {
            self.by_use.remove(last_use);
            *last_use = now;
            item.use_image(window)
        } else {
            let item = ImageCacheItem::new(resource, cx);
            let result = item.use_image(window);
            self.items.insert(resource.clone(), (item, now));
            result
        };
        self.by_use.insert(now, resource.clone());
        self.evict(window, cx);
        result
    }
}
