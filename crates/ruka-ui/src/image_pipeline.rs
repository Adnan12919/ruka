//! Shared `El` image rendering helper backed directly by Rune's native `Image` and `SurfaceFit`.

use ruka_core::reader::FitMode;
use rune::{El, Image, SurfaceFit, el};

/// Render any decoded Rune [`Image`] using Ruka's unified fit mapping.
pub fn page_el(image: &Image, fit: FitMode) -> El {
    match fit {
        FitMode::FitPage => el().w_full().h_full().pixels_fit(image.pixels(), SurfaceFit::Fit),
        FitMode::FitWidth => el().w_full().pixels(image.pixels()),
        FitMode::FitHeight => el().h_full().pixels(image.pixels()),
        FitMode::Original => el().pixels(image.pixels()),
    }
}

/// Render a cover thumbnail filling its card bounds via Rune's `SurfaceFit::Fill`.
pub fn cover_el(image: &Image) -> El {
    el().w_full().h_full().pixels_fit(image.pixels(), SurfaceFit::Fill)
}
