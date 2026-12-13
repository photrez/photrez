//! The tile patch DTO: one absolute tile region of RGBA pixels (the changed
//! region only).

/// One absolute tile region of RGBA pixels (the changed region only).
#[derive(Debug, Clone, PartialEq)]
pub struct TilePatch {
    pub x: i64,
    pub y: i64,
    pub w: usize,
    pub h: usize,
    pub data: Vec<u8>,
}
