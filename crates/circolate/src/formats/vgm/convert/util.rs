//! Small numeric helpers shared by the VGM analysis modules.

pub(crate) fn rd32(b: &[u8], o: usize) -> u32 {
    if o + 4 <= b.len() {
        u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
    } else { 0 }
}
