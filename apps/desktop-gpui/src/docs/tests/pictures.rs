//! Pictures in docs, as they're drawn.

use gpui::TestAppContext;
use yapp_domain::Tone;
use yapp_protocol::docs::picture_address;

use super::{Fx, PICTURE, gamers};

/// Two frames, a second each.
fn moving() -> Vec<u8> {
    let mut gif = Vec::new();
    let mut frames = image::codecs::gif::GifEncoder::new(&mut gif);
    for shade in [0, 255] {
        let picture = image::RgbaImage::from_pixel(8, 6, image::Rgba([shade, shade, shade, 255]));
        let second = image::Delay::from_numer_denom_ms(1000, 1);
        let frame = image::Frame::from_parts(picture, 0, 0, second);
        frames.encode_frame(frame).unwrap();
    }
    drop(frames);
    gif
}

/// House rules has `file` as a picture of the way in, and is open.
fn at_a_picture<'a>(cx: &'a mut TestAppContext, tone: Tone, file: &[u8]) -> Fx<'a> {
    let mut f = gamers(cx, false);
    let client = f.shell(|s, _, _| s.client.clone());
    f.o.rt.block_on(client.set_own_tone(Some(tone))).unwrap();
    let address = picture_address(PICTURE);
    f.meanwhile(&format!("Look\n![The way in]({address})"));
    // As if it had been fetched before.
    let doc = f.kept.lock().unwrap().docs[0][0].summary.id;
    let dir = f.o.dir.path().join("served-attachments");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("doc-{doc}-{PICTURE}")), file).unwrap();
    f.click("open-docs");
    f.sees("TreeItem", "House rules. Tom, just now");
    f.click("doc-House rules");
    f.sees("Image", "The way in");
    f
}

#[gpui::test]
fn a_picture_that_moves_waits_for_play_in_focus(cx: &mut TestAppContext) {
    let mut f = at_a_picture(cx, Tone::Focus, &moving());
    f.sees("Button", "Play The way in");
    f.click("doc-picture-play-1");
    assert!(!f.has("Button", "Play The way in"), "{:#?}", f.named());
}

#[gpui::test]
fn elsewhere_a_picture_that_moves_plays_by_itself(cx: &mut TestAppContext) {
    let mut f = at_a_picture(cx, Tone::Play, &moving());
    crate::form::testing::run_jobs(&f.o.rt, f.o.cx);
    assert!(!f.has("Button", "Play The way in"), "{:#?}", f.named());
}

/// `file` is let go when its page is left, for the list or for a channel.
fn is_let_go(cx: &mut TestAppContext, file: &[u8]) {
    let mut f = at_a_picture(cx, Tone::Play, file);
    let page = f.shell(|s, _, _| s.docs_page().cloned().unwrap());
    let here = |f: &mut Fx<'_>| page.read_with(f.o.cx, |p, cx| p.pictures_here(cx));
    assert_eq!(here(&mut f), 1);
    f.keys("escape");
    assert_eq!(here(&mut f), 0);
    f.click("doc-House rules");
    f.sees("Image", "The way in");
    f.click("row-plans");
    assert_eq!(here(&mut f), 0);
}

#[gpui::test]
fn a_photo_is_let_go_when_its_page_is_left(cx: &mut TestAppContext) {
    let photo = image::RgbaImage::new(30, 20);
    is_let_go(cx, &yapp_rendition::samples::png(&photo));
}

#[gpui::test]
fn a_picture_that_moves_is_let_go_when_its_page_is_left(cx: &mut TestAppContext) {
    is_let_go(cx, &moving());
}
