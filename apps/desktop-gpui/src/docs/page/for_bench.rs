//! A page that's there without a server, for pictures of it.

use std::path::PathBuf;

use gpui::Context;
use yapp_domain::DocPictureId;
use yapp_protocol::docs::DocDto;
use yapp_protocol::http::ImageInfo;

use super::{DocsPage, Inside, Part, Text, read_with};
use crate::remote::Remote;

impl DocsPage {
    /// `doc` is open, and the picture in it is here.
    pub(in crate::docs) fn shows_for_bench(
        &mut self,
        doc: DocDto,
        (id, size, file): (DocPictureId, ImageInfo, PathBuf),
        cx: &mut Context<Self>,
    ) {
        let reader = self.pictures.update(cx, |pictures, cx| {
            let reader = read_with(pictures, doc.summary.id, &doc.text, cx);
            pictures.has_for_bench(id, size, file);
            reader
        });
        self.inside = Some(Inside {
            about: doc.summary.clone(),
            part: Part::Newest,
            text: Remote::Loaded(Text { doc, reader }),
            live: None,
            _load: None,
        });
        cx.notify();
    }
}
