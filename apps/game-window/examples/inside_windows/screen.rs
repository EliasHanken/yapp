//! Looking at the screen as a person would: what Windows put there, whoever drew it.

#![allow(unsafe_code)] // Calls into Windows, each with memory of its own.

use std::io;
use std::path::Path;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, GetDeviceCaps, HBITMAP, HDC, HGDIOBJ,
    ReleaseDC, SRCCOPY, SelectObject, VREFRESH,
};

/// A part of the screen, read again and again.
pub struct Look {
    screen: HDC,
    memory: HDC,
    picture: HBITMAP,
    before: HGDIOBJ,
    pixels: *const u32,
    width: i32,
    height: i32,
}

impl Look {
    pub fn new(width: i32, height: i32) -> windows_core::Result<Look> {
        let about = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // From the top down.
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // Safety: everything made here is let go of in `drop`.
        unsafe {
            let screen = GetDC(None);
            let memory = CreateCompatibleDC(Some(screen));
            let mut pixels = std::ptr::null_mut();
            let picture =
                CreateDIBSection(Some(memory), &about, DIB_RGB_COLORS, &mut pixels, None, 0)?;
            let before = SelectObject(memory, picture.into());
            Ok(Look {
                screen,
                memory,
                picture,
                before,
                pixels: pixels.cast(),
                width,
                height,
            })
        }
    }

    /// Reads it from here on the screen: rows of 0x00RRGGBB.
    pub fn at(&mut self, x: i32, y: i32) -> windows_core::Result<&[u32]> {
        // Safety: the memory is as large as the picture and lives as long as `self`.
        unsafe {
            BitBlt(
                self.memory,
                0,
                0,
                self.width,
                self.height,
                Some(self.screen),
                x,
                y,
                SRCCOPY,
            )?;
            let _ = GdiFlush();
            let many = (self.width * self.height) as usize;
            Ok(std::slice::from_raw_parts(self.pixels, many))
        }
    }

    pub fn refresh_rate(&self) -> i32 {
        // Safety: a plain question.
        unsafe { GetDeviceCaps(Some(self.screen), VREFRESH) }
    }
}

impl Drop for Look {
    fn drop(&mut self) {
        // Safety: what `new` made, in the opposite order.
        unsafe {
            SelectObject(self.memory, self.before);
            let _ = DeleteObject(self.picture.into());
            let _ = DeleteDC(self.memory);
            ReleaseDC(None, self.screen);
        }
    }
}

/// This part of the screen as a picture file.
pub fn save(part: RECT, file: &Path) -> io::Result<()> {
    let (width, height) = (part.right - part.left, part.bottom - part.top);
    let mut look = Look::new(width, height)?;
    let pixels = look.at(part.left, part.top)?;
    let mut bytes = Vec::with_capacity(54 + pixels.len() * 4);
    bytes.extend(b"BM");
    for number in [54 + pixels.len() as u32 * 4, 0, 54, 40] {
        bytes.extend(number.to_le_bytes());
    }
    bytes.extend(width.to_le_bytes());
    bytes.extend((-height).to_le_bytes());
    bytes.extend([1, 0, 32, 0]);
    bytes.extend([0; 24]);
    for pixel in pixels {
        bytes.extend((pixel | 0xff00_0000).to_le_bytes());
    }
    std::fs::write(file, bytes)
}
