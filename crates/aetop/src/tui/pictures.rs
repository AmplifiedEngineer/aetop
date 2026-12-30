// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! The images of a conversation, drawn with what the terminal supports: the
//! Kitty, iTerm2 or Sixel protocol, else half blocks.

use aekit::tui::ratatui::layout::Size;
use base64::Engine;
use image::{DynamicImage, ImageReader, Limits};
use ratatui_image::picker::Picker;
use ratatui_image::sliced::SlicedProtocol;
use std::collections::HashMap;
use std::io::Cursor;

/// The most rows and columns an image takes, so the text around it stays in reach.
const MAX_ROWS: u16 = 10;
const MAX_COLUMNS: u16 = 60;
/// The widest and the tallest image that is decoded, in pixels.
const MAX_PIXELS: u32 = 8192;
/// The most memory one decode may take.
const MAX_DECODE_BYTES: u64 = 128 * 1024 * 1024;

/// Asks the terminal what it can draw. It reads the answer from the input, so
/// it must run in raw mode and before the event loop.
pub(super) fn ask_terminal() -> Picker {
    Picker::from_query_stdio().unwrap_or_else(|_| Picker::halfblocks())
}

fn reader(data: &str) -> Option<ImageReader<Cursor<Vec<u8>>>> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()?;
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_PIXELS);
    limits.max_image_height = Some(MAX_PIXELS);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    Some(reader)
}

fn decode(data: &str) -> Option<DynamicImage> {
    reader(data)?.decode().ok()
}

/// The cells of an image of `pixels` in `columns`: its own size, or smaller to
/// fit, with its shape kept.
fn cells(pixels: (u32, u32), cell: (u16, u16), columns: u16) -> Size {
    let (width, height) = (f64::from(pixels.0.max(1)), f64::from(pixels.1.max(1)));
    let (cell_w, cell_h) = (f64::from(cell.0.max(1)), f64::from(cell.1.max(1)));
    let columns = columns.min(MAX_COLUMNS);
    let scale = (f64::from(columns) * cell_w / width)
        .min(f64::from(MAX_ROWS) * cell_h / height)
        .min(1.0);
    let in_cells = |pixels: f64, cell: f64, most: u16| {
        ((pixels * scale / cell).ceil() as u16).clamp(1, most.max(1))
    };
    Size::new(
        in_cells(width, cell_w, columns),
        in_cells(height, cell_h, MAX_ROWS),
    )
}

/// The images of one window, each prepared when it first comes into view.
pub(super) struct Pictures {
    picker: Picker,
    ready: HashMap<usize, Option<SlicedProtocol>>,
}

impl Pictures {
    pub(super) fn new(picker: Picker) -> Pictures {
        Pictures {
            picker,
            ready: HashMap::new(),
        }
    }

    /// The cells the image in `data` takes in `columns`, `None` for data that
    /// is no image.
    pub(super) fn size(&self, data: &str, columns: u16) -> Option<Size> {
        let pixels = reader(data)?.into_dimensions().ok()?;
        let font = self.picker.font_size();
        Some(cells(pixels, (font.width, font.height), columns))
    }

    /// Forgets what was prepared for another width.
    pub(super) fn clear(&mut self) {
        self.ready.clear();
    }

    /// Prepares image `id` at `size`, once. This decodes and encodes the image.
    pub(super) fn prepare(&mut self, id: usize, data: &str, size: Size) {
        let picker = &self.picker;
        self.ready
            .entry(id)
            .or_insert_with(|| SlicedProtocol::new(picker, decode(data)?, Some(size)).ok());
    }

    pub(super) fn get(&self, id: usize) -> Option<&SlicedProtocol> {
        self.ready.get(&id)?.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_image_shrinks_to_fit_and_a_small_one_keeps_its_size() {
        let cell = (10, 20);

        assert_eq!(cells((2000, 1000), cell, 100), Size::new(40, 10));
        assert_eq!(cells((2000, 200), cell, 100), Size::new(60, 3));
        assert_eq!(cells((30, 40), cell, 100), Size::new(3, 2));
        assert_eq!(cells((0, 0), cell, 0), Size::new(1, 1));
    }

    #[test]
    fn data_that_is_no_image_has_no_size() {
        let pictures = Pictures::new(Picker::halfblocks());

        assert_eq!(pictures.size("not base64!", 40), None);
        assert_eq!(pictures.size("aGVsbG8=", 40), None);
    }
}
