//! Extension icons decoded once into egui textures.

use std::collections::HashMap;
use std::path::Path;

const MAX_ICON_SIDE: u32 = 128;

#[derive(Default)]
pub struct IconCache {
    textures: HashMap<String, Option<egui::TextureHandle>>,
}

impl IconCache {
    /// The icon's texture, decoded on first use. A file that fails to decode is not retried.
    pub fn get(&mut self, ctx: &egui::Context, id: &str, path: Option<&Path>) -> Option<egui::TextureId> {
        if let Some(entry) = self.textures.get(id) {
            return entry.as_ref().map(egui::TextureHandle::id);
        }
        let handle = path.and_then(|p| load(ctx, id, p));
        let tex = handle.as_ref().map(egui::TextureHandle::id);
        self.textures.insert(id.to_owned(), handle);
        tex
    }

    pub fn forget(&mut self, id: &str) {
        self.textures.remove(id);
    }
}

fn load(ctx: &egui::Context, id: &str, path: &Path) -> Option<egui::TextureHandle> {
    let mut img = match image::open(path) {
        Ok(img) => img,
        Err(e) => {
            log::warn!("extension icon {}: {e}", path.display());
            return None;
        },
    };
    if img.width() > MAX_ICON_SIDE || img.height() > MAX_ICON_SIDE {
        img = img.thumbnail(MAX_ICON_SIDE, MAX_ICON_SIDE);
    }
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
    Some(ctx.load_texture(format!("extension-icon-{id}"), color, egui::TextureOptions::LINEAR))
}
