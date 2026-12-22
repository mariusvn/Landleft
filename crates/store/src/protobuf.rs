//! Writes protocol buffers, the format of `.osm.pbf` files and of vector tiles: numbered fields one after the other.

use crate::blob::put;

/// Small numbers for small values, positive or negative.
pub fn zigzag(value: i64) -> u64 {
    ((value << 1) ^ (value >> 63)) as u64
}

/// The bytes of a message being written. Fields must come as its reader wants them: almost none cares.
#[derive(Clone, Default, PartialEq, Eq, Hash, Debug)]
pub struct Message(pub Vec<u8>);

impl Message {
    pub fn number(&mut self, field: u32, value: u64) {
        put(&mut self.0, (field as u64) << 3);
        put(&mut self.0, value);
    }

    pub fn double(&mut self, field: u32, value: f64) {
        put(&mut self.0, (field as u64) << 3 | 1);
        self.0.extend(value.to_le_bytes());
    }

    /// Bytes, a text or a message inside this one.
    pub fn bytes(&mut self, field: u32, bytes: &[u8]) {
        put(&mut self.0, (field as u64) << 3 | 2);
        put(&mut self.0, bytes.len() as u64);
        self.0.extend_from_slice(bytes);
    }

    /// A list of numbers.
    pub fn packed(&mut self, field: u32, values: impl IntoIterator<Item = u64>) {
        let mut bytes = Vec::new();
        values.into_iter().for_each(|value| put(&mut bytes, value));
        if !bytes.is_empty() {
            self.bytes(field, &bytes);
        }
    }

    /// The same, each as its difference with the one before.
    pub fn packed_deltas(&mut self, field: u32, values: impl IntoIterator<Item = i64>) {
        let mut last = 0i64;
        self.packed(field, values.into_iter().map(|value| zigzag(value.wrapping_sub(std::mem::replace(&mut last, value)))));
    }
}
