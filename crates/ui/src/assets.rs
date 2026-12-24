use gpui::*;
pub(super) struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
        let asset = match path {
            "brand/rustcom.png" => Some(include_bytes!("../assets/rustcom.png").as_slice()),
            "icons/info.svg" => Some(include_bytes!("../assets/icons/info.svg").as_slice()),
            "icons/search.svg" => Some(include_bytes!("../assets/icons/search.svg").as_slice()),
            "icons/refresh.svg" => Some(include_bytes!("../assets/icons/refresh.svg").as_slice()),
            "icons/voice.svg" => Some(include_bytes!("../assets/icons/voice.svg").as_slice()),
            _ => None,
        };
        if let Some(asset) = asset {
            return Ok(Some(std::borrow::Cow::Borrowed(asset)));
        }
        gpui_kit_assets::AllAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut assets = gpui_kit_assets::AllAssets.list(path)?;
        for asset in [
            "brand/rustcom.png",
            "icons/info.svg",
            "icons/search.svg",
            "icons/refresh.svg",
            "icons/voice.svg",
        ] {
            if asset.starts_with(path) {
                assets.push(asset.into());
            }
        }
        Ok(assets)
    }
}
