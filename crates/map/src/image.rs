//! Pictures and their PNG files.

use std::hash::{DefaultHasher, Hasher};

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

    /// What `png` made. None: it is something else, or one of its sides has more pixels than this.
    pub fn from_png(file: &[u8], longest_side: u32) -> Option<Image> {
        let mut reader = png::Decoder::new(std::io::Cursor::new(file)).read_info().ok()?;
        let (width, height) = reader.info().size();
        if width.max(height) > longest_side || reader.output_color_type() != (png::ColorType::Rgb, png::BitDepth::Eight) {
            return None;
        }
        let mut rgb = vec![0; reader.output_buffer_size()?];
        reader.next_frame(&mut rgb).ok()?;
        let rgba = rgb.as_chunks::<3>().0.iter().flat_map(|&[red, green, blue]| [red, green, blue, 255]).collect();
        Some(Image { width, height, rgba })
    }

    /// The picture cut into square tiles of this side, in pixels: rows from the north, each from the west.
    pub fn tiles_png(&self, side: u32, compression: Compression) -> Vec<Vec<u8>> {
        let (columns, rows) = (self.width / side, self.height / side);
        (0..rows).flat_map(|row| (0..columns).map(move |column| self.part_png(column * side, row * side, side, side, compression))).collect()
    }

    /// One of the files of `tiles_png`.
    pub fn tile_png(&self, side: u32, rank: usize, compression: Compression) -> Vec<u8> {
        let columns = self.width / side;
        self.part_png(rank as u32 % columns * side, rank as u32 / columns * side, side, side, compression)
    }

    /// The same number for the same picture, of one of the files of `tiles_png`.
    pub(crate) fn tile_version(&self, side: u32, rank: usize) -> u64 {
        let columns = self.width / side;
        let (left, top) = (rank as u32 % columns * side, rank as u32 / columns * side);
        let mut hasher = DefaultHasher::new();
        for y in top..top + side {
            let start = (y as usize * self.width as usize + left as usize) * 4;
            hasher.write(&self.rgba[start..start + side as usize * 4]);
        }
        hasher.finish()
    }

    /// The square picture that was cut into these tiles; None if they are not such tiles.
    pub(crate) fn from_tiles_png(tiles: &[&[u8]]) -> Option<Image> {
        let columns = tiles.len().isqrt();
        let mut image = Image { width: 0, height: 0, rgba: Vec::new() };
        for (rank, file) in tiles.iter().enumerate() {
            let mut reader = png::Decoder::new(std::io::Cursor::new(file)).read_info().ok()?;
            let mut rgb = vec![0; reader.output_buffer_size()?];
            let info = reader.next_frame(&mut rgb).ok()?;
            let side = info.width as usize;
            if rank == 0 {
                (image.width, image.height) = ((side * columns) as u32, (side * columns) as u32);
                image.rgba = vec![255; side * columns * side * columns * 4];
            }
            if info.color_type != png::ColorType::Rgb || info.height != info.width || side * columns != image.width as usize || side == 0 {
                return None;
            }
            for (row, pixels) in rgb.chunks_exact(side * 3).enumerate() {
                let start = ((rank / columns * side + row) * side * columns + rank % columns * side) * 4;
                for (to, from) in image.rgba[start..start + side * 4].as_chunks_mut::<4>().0.iter_mut().zip(pixels.as_chunks::<3>().0) {
                    to[..3].copy_from_slice(from);
                }
            }
        }
        (columns * columns == tiles.len() && columns > 0).then_some(image)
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
