//! Pixel checks shared by native selection tests rendered at scale 1.
use i_slint_backend_testing::ElementHandle;
use slint::{Rgba8Pixel, SharedPixelBuffer};

/// Sample the centered glyph inside its hit target without rounded corners,
/// surrounding labels or the row highlight behind the control.
pub fn glyph(frame: &SharedPixelBuffer<Rgba8Pixel>, target: &ElementHandle) -> Vec<Rgba8Pixel> {
    let origin = target.absolute_position();
    let size = target.size();
    let left = (origin.x + size.width / 4.).round() as usize;
    let top = (origin.y + size.height / 4.).round() as usize;
    frame
        .as_slice()
        .chunks_exact(frame.width() as usize)
        .skip(top)
        .take(size.height as usize / 2)
        .flat_map(|line| &line[left..left + size.width as usize / 2])
        .copied()
        .collect()
}
