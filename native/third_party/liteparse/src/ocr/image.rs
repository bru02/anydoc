use std::borrow::Cow;

use image::ImageDecoder;
use serde::{Deserialize, Serialize};

use crate::error::LiteParseError;

/// File encoding accepted by OCR engines that receive compressed images.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum OcrImageFormat {
    Jpeg,
    Png,
}

impl OcrImageFormat {
    pub fn mime_type(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
        }
    }

    pub fn file_name(self) -> &'static str {
        match self {
            Self::Jpeg => "image.jpg",
            Self::Png => "image.png",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncodedOcrImage {
    #[serde(with = "base64_bytes")]
    pub data: Vec<u8>,
    pub format: OcrImageFormat,
}

/// Layout of OCR pixels: rows tightly packed, top row first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OcrPixelFormat {
    /// 1 byte per pixel, Rec. 601 luma.
    Gray8,
    /// 3 bytes per pixel: red, green, blue.
    #[default]
    Rgb8,
    /// 4 bytes per pixel: blue, green, red, then an unused byte. PDFium renders
    /// this layout natively, so the page is rasterized into the buffer the
    /// engine receives, with no conversion pass or second page-sized buffer.
    Bgrx8,
}

impl OcrPixelFormat {
    pub fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Gray8 => 1,
            Self::Rgb8 => 3,
            Self::Bgrx8 => 4,
        }
    }
}

/// One OCR image, with exactly one representation. Consumers borrow matching
/// data and convert only when they need another representation. Pixel edits
/// consume the image into pixels so stale encoded bytes cannot survive them.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OcrImage {
    Pixels {
        #[serde(with = "base64_bytes")]
        data: Vec<u8>,
        width: u32,
        height: u32,
        format: OcrPixelFormat,
    },
    Encoded {
        image: EncodedOcrImage,
        width: u32,
        height: u32,
    },
}

impl OcrImage {
    pub fn dimensions(&self) -> (u32, u32) {
        match self {
            Self::Pixels { width, height, .. } | Self::Encoded { width, height, .. } => {
                (*width, *height)
            }
        }
    }

    /// Read image headers and retain JPEG/PNG bytes when no normalization is
    /// needed. Alpha, higher bit depths and EXIF orientation are normalized to
    /// RGB pixels, preserving the raw pixel frame used for page coordinates.
    pub fn from_file(path: &str) -> Result<Self, LiteParseError> {
        let bytes = std::fs::read(path)?;
        let reader = image::ImageReader::new(std::io::Cursor::new(bytes.as_slice()))
            .with_guessed_format()?;
        let format = match reader.format() {
            Some(image::ImageFormat::Jpeg) => Some(OcrImageFormat::Jpeg),
            Some(image::ImageFormat::Png) => Some(OcrImageFormat::Png),
            _ => None,
        };
        let mut decoder = reader.into_decoder()?;
        let (width, height) = decoder.dimensions();
        let mut limits = image::Limits::default();
        limits.reserve(decoder.total_bytes())?;
        decoder.set_limits(limits)?;
        if matches!(
            decoder.color_type(),
            image::ColorType::Rgb8 | image::ColorType::L8
        ) && let Some(format) = format
            && decoder.orientation()? == image::metadata::Orientation::NoTransforms
        {
            drop(decoder);
            return Ok(Self::Encoded {
                image: EncodedOcrImage {
                    data: bytes,
                    format,
                },
                width,
                height,
            });
        }
        Ok(Self::Pixels {
            data: decoded_pixels(
                image::DynamicImage::from_decoder(decoder)?,
                OcrPixelFormat::Rgb8,
            ),
            width,
            height,
            format: OcrPixelFormat::Rgb8,
        })
    }

    pub fn pixels(&self, format: OcrPixelFormat) -> Result<Cow<'_, [u8]>, LiteParseError> {
        match self {
            Self::Pixels {
                data,
                format: source,
                ..
            } if *source == format => Ok(Cow::Borrowed(data)),
            Self::Pixels {
                data,
                format: source,
                ..
            } => Ok(Cow::Owned(convert_pixels(data, *source, format))),
            Self::Encoded { image, .. } => Ok(Cow::Owned(decoded_pixels(
                image::load_from_memory(&image.data)?,
                format,
            ))),
        }
    }

    pub fn into_pixels(self, format: OcrPixelFormat) -> Result<Vec<u8>, LiteParseError> {
        match self {
            Self::Pixels {
                data,
                format: source,
                ..
            } if source == format => Ok(data),
            image => Ok(image.pixels(format)?.into_owned()),
        }
    }

    pub fn encoded(&self) -> Result<Cow<'_, EncodedOcrImage>, LiteParseError> {
        match self {
            Self::Encoded { image, .. } => Ok(Cow::Borrowed(image)),
            Self::Pixels {
                data,
                width,
                height,
                format,
            } => {
                // The PNG encoder reads 1 or 3 bytes per pixel as luma or RGB,
                // but 4 as RGBA, so BGRx is reordered first.
                let data = match format {
                    OcrPixelFormat::Bgrx8 => {
                        Cow::Owned(convert_pixels(data, *format, OcrPixelFormat::Rgb8))
                    }
                    _ => Cow::Borrowed(data.as_slice()),
                };
                Ok(Cow::Owned(EncodedOcrImage {
                    data: crate::extract::encode_pixels_png(&data, *width, *height)?,
                    format: OcrImageFormat::Png,
                }))
            }
        }
    }
}

fn rgb_luma(rgb: &[u8]) -> u8 {
    // Match PDF rendering's integer Rec. 601 conversion.
    ((77 * u32::from(rgb[0]) + 150 * u32::from(rgb[1]) + 29 * u32::from(rgb[2])) >> 8) as u8
}

/// Reorders or reduces packed pixels from one layout to another.
fn convert_pixels(data: &[u8], from: OcrPixelFormat, to: OcrPixelFormat) -> Vec<u8> {
    let rgb = |px: &[u8]| match from {
        OcrPixelFormat::Gray8 => [px[0]; 3],
        OcrPixelFormat::Rgb8 => [px[0], px[1], px[2]],
        OcrPixelFormat::Bgrx8 => [px[2], px[1], px[0]],
    };
    let pixels = data.chunks_exact(from.bytes_per_pixel());
    let mut out = Vec::with_capacity(pixels.len() * to.bytes_per_pixel());
    for px in pixels {
        let [r, g, b] = rgb(px);
        match to {
            OcrPixelFormat::Gray8 => out.push(rgb_luma(&[r, g, b])),
            OcrPixelFormat::Rgb8 => out.extend_from_slice(&[r, g, b]),
            OcrPixelFormat::Bgrx8 => out.extend_from_slice(&[b, g, r, 255]),
        }
    }
    out
}

fn decoded_pixels(image: image::DynamicImage, format: OcrPixelFormat) -> Vec<u8> {
    match (image, format) {
        (image::DynamicImage::ImageLuma8(image), OcrPixelFormat::Gray8) => image.into_raw(),
        (image, format) if !image.color().has_alpha() => {
            let rgb = image.into_rgb8();
            match format {
                OcrPixelFormat::Rgb8 => rgb.into_raw(),
                format => convert_pixels(rgb.as_raw(), OcrPixelFormat::Rgb8, format),
            }
        }
        (image, format) => {
            let rgba = image.into_rgba8();
            let mut rgb = Vec::with_capacity(rgba.width() as usize * rgba.height() as usize * 3);
            for pixel in rgba.pixels() {
                let alpha = u32::from(pixel[3]);
                rgb.extend(
                    [pixel[0], pixel[1], pixel[2]]
                        .map(|c| ((u32::from(c) * alpha + 255 * (255 - alpha) + 127) / 255) as u8),
                );
            }
            match format {
                OcrPixelFormat::Rgb8 => rgb,
                format => convert_pixels(&rgb, OcrPixelFormat::Rgb8, format),
            }
        }
    }
}

mod base64_bytes {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let encoded = String::deserialize(deserializer)?;
        STANDARD.decode(encoded).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alpha_images_are_materialized_on_white_before_rgb_or_grayscale_ocr() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("alpha.png");
        image::RgbaImage::from_raw(3, 1, vec![0, 0, 255, 0, 0, 0, 0, 128, 0, 0, 255, 255])
            .unwrap()
            .save(&path)
            .unwrap();
        let image = OcrImage::from_file(path.to_str().unwrap()).unwrap();
        assert!(matches!(image, OcrImage::Pixels { .. }));
        assert_eq!(
            image.pixels(OcrPixelFormat::Rgb8).unwrap().as_ref(),
            [255, 255, 255, 127, 127, 127, 0, 0, 255]
        );
        assert_eq!(
            image.pixels(OcrPixelFormat::Gray8).unwrap().as_ref(),
            [255, 127, 28]
        );
        assert_eq!(
            image.pixels(OcrPixelFormat::Bgrx8).unwrap().as_ref(),
            [255, 255, 255, 255, 127, 127, 127, 255, 255, 0, 0, 255]
        );
    }

    #[test]
    fn bgrx_pixels_convert_to_every_layout() {
        let image = OcrImage::Pixels {
            data: vec![10, 20, 200, 0, 255, 255, 255, 0],
            width: 2,
            height: 1,
            format: OcrPixelFormat::Bgrx8,
        };
        assert_eq!(
            image.pixels(OcrPixelFormat::Rgb8).unwrap().as_ref(),
            [200, 20, 10, 255, 255, 255]
        );
        assert_eq!(
            image.pixels(OcrPixelFormat::Gray8).unwrap().as_ref(),
            [73, 255]
        );
        let png = image.encoded().unwrap();
        let decoded = image::load_from_memory(&png.data).unwrap().into_rgb8();
        assert_eq!(decoded.into_raw(), [200, 20, 10, 255, 255, 255]);
    }
}
