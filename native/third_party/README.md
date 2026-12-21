# Vendored LiteParse crates

`liteparse` 2.26.0 and `liteparse-pdfium` 1.19.0 from crates.io (Apache-2.0,
https://github.com/run-llama/liteparse), wired in through `[patch.crates-io]`
in the workspace `Cargo.toml`. Only `anydoc-mobile` depends on them.

The commit "Vendor liteparse 2.26.0 and liteparse-pdfium 1.19.0 unchanged"
holds the crates as published (minus Cargo's registry bookkeeping files and
examples), so `git diff` against it shows exactly what this fork changed.

## Upgrading

Replace both directories with the new crate sources, reapply the local
changes, and update the versions pinned in `native/Cargo.toml` and in the
LiteParse license notice in `scripts/build-native.mjs`. When the new
`liteparse-pdfium-sys` moves to another PDFium branch, move the mobile PDFium
build with it: the branch, version and run-llama/pdfium-binaries commit in
`.github/workflows/pdfium.yml`, `native/pdfium.json` (with the macOS asset
hashes from the crate's `build.rs`), and the framework version in
`scripts/build-native.mjs`. Delete this directory
and the patch entries once upstream ships the same behavior.

## Local changes

- `liteparse`: `OcrEngine::pixel_format` and `OcrPixelFormat` (`Gray8`, `Rgb8`,
  `Bgrx8`) let an engine choose the raster layout it receives; the default
  follows `prefers_grayscale`, so existing engines are unchanged.
  `OcrImage::Pixels` carries a `format` instead of `grayscale`, and
  `OcrRenderOptions::grayscale` became `pixel_format`. For `Bgrx8` the OCR
  render skips the BGRA bitmap and its RGB conversion, so a page holds one
  buffer instead of two.
- `liteparse`: the `http-ocr` feature (on by default) gates the OCR server
  client, and reqwest is optional, so embedders with their own engine link no
  HTTP or TLS stack. `image` decodes PNG, JPEG, GIF, WebP, BMP and TIFF instead
  of `default-formats`, which added an AV1 encoder and OpenEXR.
- `liteparse-pdfium`: `Page::render_bgrx_with_form` renders into a Rust-owned
  buffer through `FPDFBitmap_CreateEx`, so the pixels outlive the PDFium lock
  without a copy.
