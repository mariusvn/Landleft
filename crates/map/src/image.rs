//! Pictures and their PNG files.

/// How hard to work on the size of a PNG file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Compression {
    /// For tiles drawn while someone waits.
    Fast,
    /// Ten times slower for files 5 to 18 % smaller: for exports.
    Balanced,
}

/// An opaque picture.
#[derive(Clone, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    /// Four bytes per pixel, row after row; the last one is 255.
    pub rgba: Vec<u8>,
}

impl Image {
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 3] {
        let at = (y as usize * self.width as usize + x as usize) * 4;
        [self.rgba[at], self.rgba[at + 1], self.rgba[at + 2]]
    }

    /// The whole picture in one file.
    pub fn png(&self, compression: Compression) -> Vec<u8> {
        self.part_png(0, 0, self.width, self.height, compression)
    }

    /// The picture cut into square tiles of this side, in pixels: rows from the north, each from the west.
    pub fn tiles_png(&self, side: u32, compression: Compression) -> Vec<Vec<u8>> {
        let (columns, rows) = (self.width / side, self.height / side);
        (0..rows).flat_map(|row| (0..columns).map(move |column| self.part_png(column * side, row * side, side, side, compression))).collect()
    }

    fn part_png(&self, left: u32, top: u32, width: u32, height: u32, compression: Compression) -> Vec<u8> {
        let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
        for y in top..top + height {
            let start = (y as usize * self.width as usize + left as usize) * 4;
            rgb.extend(self.rgba[start..start + width as usize * 4].as_chunks::<4>().0.iter().flat_map(|pixel| [pixel[0], pixel[1], pixel[2]]));
        }
        let mut file = Vec::new();
        let mut encoder = png::Encoder::new(&mut file, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(match compression {
            Compression::Fast => png::Compression::Fast,
            Compression::Balanced => png::Compression::Balanced,
        });
        encoder.write_header().and_then(|mut writer| writer.write_image_data(&rgb)).expect("a complete picture, written to memory");
        file
    }
}
