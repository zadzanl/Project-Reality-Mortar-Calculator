//! Saving one frame to a PNG, for checking the UI while developing.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use eframe::egui::{ColorImage, Context, ScreenshotCallback, ViewportCommand};

/// Frames to let layout, textures and fonts settle before capturing.
const SETTLE_FRAMES: u32 = 10;

pub(crate) struct Screenshot {
    path: PathBuf,
    frames: u32,
    saved: Arc<AtomicBool>,
}

impl Screenshot {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            frames: 0,
            saved: Arc::default(),
        }
    }

    /// Call every frame: captures once `ready`, then closes the window.
    pub fn tick(&mut self, context: &Context, ready: bool) {
        context.request_repaint();
        if !ready {
            return;
        }
        self.frames += 1;
        if self.frames == SETTLE_FRAMES {
            let (path, saved) = (self.path.clone(), Arc::clone(&self.saved));
            let capture = ScreenshotCallback::new(move |image| {
                if let Err(error) = write_png(&path, &image) {
                    eprintln!("screenshot: {error}");
                }
                saved.store(true, Ordering::Release);
            });
            context.send_viewport_cmd(ViewportCommand::Screenshot(capture));
        }
        if self.saved.load(Ordering::Acquire) {
            context.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}

fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg())
        })
    })
}

fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    png.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = png.len();
    png.extend_from_slice(kind);
    png.extend_from_slice(data);
    let check = crc32(&png[start..]);
    png.extend_from_slice(&check.to_be_bytes());
}

fn write_png(path: &Path, image: &ColorImage) -> io::Result<()> {
    let [width, height] = image.resolution();
    let mut rows = Vec::with_capacity(height * (width * 3 + 1));
    for row in image.pixels().chunks(width.max(1)) {
        rows.push(0); // no filter
        rows.extend(row.iter().flat_map(|p| [p.r(), p.g(), p.b()]));
    }
    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&(width as u32).to_be_bytes());
    header.extend_from_slice(&(height as u32).to_be_bytes());
    header.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut png, b"IHDR", &header);
    chunk(
        &mut png,
        b"IDAT",
        &miniz_oxide::deflate::compress_to_vec_zlib(&rows, 6),
    );
    chunk(&mut png, b"IEND", &[]);
    fs::write(path, png)
}
