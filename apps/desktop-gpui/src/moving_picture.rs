//! A picture that may have more than one frame (GIF, WebP), playing.

use gpui::{ElementId, ImageSource, Img, InteractiveElement as _, IntoElement, img};

/// The picture at `source`, `dressed`, playing if it moves.
pub(crate) fn moving_picture(
    id: impl Into<ElementId>,
    source: impl Into<ImageSource>,
    dressed: impl FnOnce(Img) -> Img,
) -> impl IntoElement {
    // GPUI plays a picture with an id (it keeps its frame there), and shows the first
    // frame of one without.
    dressed(img(source)).id(id)
}
