//! The app's icon (`assets/app-icon/`), which `build.rs` puts into the Windows program.
//! Only tests: Windows reads the icon from the program by itself.

/// The pictures in `yapp.ico`: how many pixels wide, and the file's bytes for each.
fn pictures() -> Vec<(u32, &'static [u8])> {
    let ico: &'static [u8] = include_bytes!("../assets/app-icon/yapp.ico");
    let number = |at: usize, bytes: usize| {
        ico[at..at + bytes]
            .iter()
            .rev()
            .fold(0, |n, b| n << 8 | usize::from(*b))
    };
    (0..number(4, 2))
        .map(|i| 6 + i * 16)
        .map(|entry| {
            // A width of 0 means 256.
            let width = match ico[entry] {
                0 => 256,
                w => u32::from(w),
            };
            let (length, start) = (number(entry + 8, 4), number(entry + 12, 4));
            (width, &ico[start..start + length])
        })
        .collect()
}

#[test]
fn the_icon_has_every_size_windows_asks_for() {
    // The title bar and the taskbar at 100, 125, 150 and 200 %, and Explorer's largest.
    let sizes: Vec<u32> = pictures().iter().map(|(width, _)| *width).collect();
    assert_eq!(sizes, [16, 20, 24, 32, 40, 48, 64, 256]);
}

#[test]
fn every_size_of_the_icon_can_be_drawn() {
    let ico = include_bytes!("../assets/app-icon/yapp.ico");
    let largest = image::load_from_memory_with_format(ico, image::ImageFormat::Ico)
        .expect("a readable icon")
        .into_rgba8();
    assert_eq!(largest.dimensions(), (256, 256));
    for (width, bytes) in pictures().into_iter().filter(|(width, _)| *width < 256) {
        // A header of 40 bytes, the colours, then a mask of one bit a pixel in rows of 32.
        let mask = width.div_ceil(32) * 4 * width;
        assert_eq!(bytes.len() as u32, 40 + width * width * 4 + mask, "{width}");
    }
}

#[test]
fn the_icon_has_the_number_gpui_looks_for() {
    let rc = include_str!("../assets/app-icon/yapp.rc");
    assert!(rc.lines().any(|line| line == r#"1 ICON "yapp.ico""#));
}

/// This test's own program is built with the same resources as the app.
#[cfg(windows)]
#[test]
fn the_windows_program_carries_its_icon() {
    let me = std::env::current_exe().expect("this program's path");
    let program = std::fs::read(me).expect("this program");
    // Resources start on 4 bytes, and near the end of the program.
    let holds = |picture: &[u8]| {
        (0..program.len() / 4)
            .rev()
            .any(|at| program[at * 4..].starts_with(picture))
    };
    for (width, picture) in pictures() {
        assert!(holds(picture), "the {width} px icon is in the program");
    }
}
