// What an opaque draw leaves out of the picture, one number for both reasons
// (`mod.rs::Cut`): the first alpha it keeps in bits 0..8, and in bits 8..13 its
// share of a change of detail, 0 without one. Every module of 3D draws has
// these beside it, and the shadow maps' cut casters too.

// Where a cutout draw's alpha is cut (ADR 0085): halfway below `first`, the
// first alpha (0..=255) it keeps, so no rounding decides for a texel.
fn cut_at(first: u32) -> f32 {
    return select((f32(first) - 0.5) / 255.0, 0.5, first == 128u);
}

// Whether the pixel `at` of a draw with the alpha `a` is left out. Two levels
// of detail share the pixels out (`trino_core::LodFade::has`, ADR 0132): the
// one that comes has the first 1..15 of sixteen, in an ordered 4x4 pattern,
// the one that goes (bit 12) the others.
fn cut_out(a: f32, cut: u32, at: vec2<f32>) -> bool {
    if a < cut_at(cut & 255u) {
        return true;
    }
    let share = (cut >> 8u) & 15u;
    if share == 0u {
        return false;
    }
    // The Bayer matrix by its bits (no table: indexing one costs memory).
    let p = vec2<u32>(at);
    let x = (p.x ^ p.y) & 3u;
    let y = p.y & 3u;
    let rank = ((x & 1u) << 3u) | ((y & 1u) << 2u) | (x & 2u) | ((y & 2u) >> 1u);
    return (rank < share) == ((cut & 4096u) != 0u);
}
