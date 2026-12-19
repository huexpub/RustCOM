use gpui::*;
pub(super) struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if path == "brand/rustcom.png" {
            return Ok(Some(std::borrow::Cow::Borrowed(
                include_bytes!("../assets/rustcom.png").as_slice(),
            )));
        }
        gpui_kit_assets::AllAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut assets = gpui_kit_assets::AllAssets.list(path)?;
        if "brand/rustcom.png".starts_with(path) {
            assets.push("brand/rustcom.png".into());
        }
        Ok(assets)
    }
}
