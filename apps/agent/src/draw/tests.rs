use super::*;

fn svg(inside: &str) -> String {
    format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"40\" height=\"20\">{inside}</svg>")
}

/// The colour in the middle.
fn middle(svg: &str) -> [u8; 4] {
    let picture = Pixmap::decode_png(&draw(svg).unwrap().png).unwrap();
    assert_eq!((picture.width(), picture.height()), (40, 20));
    let dot = picture.pixel(20, 10).unwrap().demultiply();
    [dot.red(), dot.green(), dot.blue(), dot.alpha()]
}

const RED: &str = "<rect width=\"40\" height=\"20\" fill=\"#f00\"/>";

#[test]
fn it_draws_shapes_and_text() {
    assert_eq!(middle(&svg(RED)), [255, 0, 0, 255]);
    if has_no_letters() {
        return;
    }
    // Whatever is asked for, and whether or not it's there.
    for font in [
        "",
        "font-family=\"Nobody Has This One\"",
        "font-family=\"monospace\"",
    ] {
        let text = format!("<text x=\"0\" y=\"20\" font-size=\"30\" {font}>MMM</text>");
        let drawn = draw(&svg(&text)).unwrap();
        assert_ne!(drawn.png, draw(&svg("")).unwrap().png, "{font}");
        drawn.checked(&[]).unwrap();
    }
    // As on a computer with fonts, but without the usual one. Whichever comes first is taken, also
    // one with nothing but emoji: the letters come from the next.
    let all = system_fonts();
    let of = |emoji: bool| all.faces().filter(move |face| is(face, "Emoji") == emoji);
    let others = of(false).filter(|face| !is(face, "Times New Roman"));
    let mut fonts = Database::new();
    for face in of(true).chain(others) {
        fonts.push_face_info(face.clone());
    }
    let text = svg("<text font-size=\"10\" y=\"10\">Boats</text>");
    draw_with(fonts, &text).unwrap().checked(&[]).unwrap();
}

/// Whether the font of `face` is called that, or has it in its name.
fn is(face: &FaceInfo, called: &str) -> bool {
    face.families.iter().any(|(name, _)| name.contains(called))
}

/// Some computers have no fonts, or one with nothing but emoji: what needs letters isn't tried there.
/// They say so past the test's own output, which nobody sees of one that passes.
fn has_no_letters() -> bool {
    let none = system_fonts().faces().all(|face| is(face, "Emoji"));
    if none {
        let test = std::thread::current();
        let test = test.name().unwrap_or("a test").to_owned();
        let _ = writeln!(
            std::io::stderr(),
            "SKIPPED, no font with letters here: {test}"
        );
    }
    none
}

/// The AI hears it, and no picture without them is kept as if all were well.
#[test]
fn words_that_dont_show_are_told() {
    let why = |fonts: Database, inside: &str| {
        let drawn = draw_with(fonts, &svg(inside)).unwrap();
        drawn.checked(&[]).err()
    };
    let said = why(Database::new(), "<text>Two <tspan>boats</tspan></text>").unwrap();
    assert!(said.contains("don't show in it: \"Two boats\"."), "{said}");
    // Without words there's nothing to miss, and these are no part of the picture.
    let none = format!("<title>A plan</title><desc>x</desc>{RED}<text> </text>");
    assert_eq!(why(Database::new(), &none), None);
    let many: String = (0..9).map(|n| format!("<text>No {n}</text>")).collect();
    let said = why(Database::new(), &many).unwrap();
    assert!(
        said.contains("\"No 2\".") && !said.contains("No 3"),
        "{said}"
    );
    if has_no_letters() {
        return;
    }
    let shows = "<text>Bl&#xE5;b&#xE6;r, office</text><text x=\"9\">B<tspan>o</tspan>o</text>";
    assert_eq!(why(system_fonts(), shows), None);
    for hidden in [
        "<text font-size=\"0\">boats</text>",
        "<defs><text>boats</text></defs>",
        "<g>boats</g>",
        // A letter that no font has: nobody may give it a meaning.
        "<text>boats&#xFFFF0;</text>",
    ] {
        let said = why(system_fonts(), &format!("{shows}{hidden}")).unwrap_or_default();
        assert!(
            said.contains("don't show in it: \"boats"),
            "{hidden}: {said}"
        );
    }
}

/// A file that's there: neither the list lets it in, nor would the reader open it.
#[test]
fn nothing_in_it_opens_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let red = dir.path().join("red.svg");
    std::fs::write(&red, svg(RED)).unwrap();
    let file = red.display().to_string();
    for link in [
        file.clone(),
        format!("file://{file}"),
        format!("data:image/svg+xml;utf8,{}", svg("").replace('"', "'")),
    ] {
        let link = link.replace('<', "&lt;");
        let image = svg(&format!(
            "<image width=\"40\" height=\"20\" href=\"{link}\"/>"
        ));
        refused(&image, "<image>");
        let tree = Tree::from_str(&image, &options(Database::new())).unwrap();
        assert!(tree.root().children().is_empty(), "{link}");
    }
    let entity = format!(
        "<!DOCTYPE svg [<!ENTITY x SYSTEM \"{file}\">]>{}",
        svg("<text>&x;</text>")
    );
    refused(&entity, "DOCTYPE");
}

fn refused(svg: &str, why: &str) {
    let said = draw(svg).unwrap_err();
    assert!(said.contains(why), "{said}: {svg}");
}

#[test]
fn only_whats_on_the_list_is_drawn() {
    let all = "<title>A plan</title><desc>x</desc><defs>\
        <linearGradient id=\"g\" x1=\"0\" x2=\"1\"><stop offset=\"0\" stop-color=\"#f00\"/></linearGradient>\
        </defs><g transform=\"scale(2)\" opacity=\"0.5\"><rect width=\"9\" height=\"9\" fill=\"url(#g)\"/>\
        <path d=\"M0 0L9 9\" stroke=\"red\" stroke-dasharray=\"2 1\"/><text x=\"1\" y=\"9\" \
        font-family=\"sans-serif\" font-weight=\"bold\">a<tspan dy=\"3\">b</tspan></text></g>";
    draw(&svg(all)).unwrap();
    for (not, says) in [
        ("<use href=\"#a\"/>", "<use>"),
        ("<symbol/>", "<symbol>"),
        ("<svg/>", "<svg>"),
        ("<style>rect { fill: red }</style>", "<style>"),
        ("<script>1</script>", "<script>"),
        ("<foreignObject/>", "<foreignObject>"),
        ("<a href=\"https://a.example\"/>", "<a>"),
        ("<pattern/>", "<pattern>"),
        ("<filter/>", "<filter>"),
        ("<marker/>", "<marker>"),
        ("<mask/>", "<mask>"),
        ("<clipPath/>", "<clipPath>"),
        ("<textPath/>", "<textPath>"),
        ("<rect style=\"fill: red\"/>", "style="),
        ("<rect class=\"a\"/>", "class="),
        ("<rect filter=\"blur(5)\"/>", "filter="),
        ("<rect mask=\"url(#m)\"/>", "mask="),
        ("<path marker-mid=\"url(#m)\"/>", "marker-mid="),
        ("<rect onload=\"x\"/>", "onload="),
        ("<linearGradient href=\"#g\"/>", "href="),
        ("<rect fill=\"url(https://a.example/x)\"/>", "fill="),
        ("<rect fill=\"url(#a) url(#b)\"/>", "fill="),
        ("<rect transform=\"url(#a)\"/>", "transform="),
        ("<text xml:space=\"preserve\"/>", "space="),
        ("<?xml-stylesheet href=\"a\"?>", "<? ?>"),
        ("<g id=\"a\"/><g id=\"a\"/>", "twice"),
    ] {
        refused(&svg(not), says);
        // By the source alone, before anything is made of it.
        assert!(source::read(&svg(not)).is_err(), "{not}");
    }
}

/// A bomb, and empty groups after it that go by the same ids.
#[test]
fn nothing_stands_for_something_else() {
    let mut all = format!("<g id=\"a0\">{RED}</g>");
    for n in 1..=9 {
        let uses = format!("<use href=\"#a{}\"/>", n - 1).repeat(10);
        all += &format!("<g id=\"a{n}\">{uses}</g>");
    }
    let empty: String = (0..=9).map(|n| format!("<g id=\"a{n}\"/>")).collect();
    source::read(&svg(&format!("{all}<use href=\"#a9\"/>{empty}"))).unwrap_err();
}

#[test]
fn what_would_take_a_lot_isnt_drawn() {
    let layers = |n: usize| {
        let (open, close) = ("<g opacity=\"0.9\">".repeat(n), "</g>".repeat(n));
        svg(&format!("{open}{RED}{RED}{close}"))
    };
    draw(&layers(MOST_LAYERS)).unwrap();
    refused(&layers(MOST_LAYERS + 1), "too much");
    refused(&svg(RED).replace("40", "1601"), "1600 pixels");
    refused("<svg", "can't be read");
    let deep = svg(&format!("{}{}", "<g>".repeat(200), "</g>".repeat(200)));
    assert_eq!(source::read(&deep).unwrap_err(), TOO_MUCH);
    // What was made out is looked at by itself, should the list ever let one through.
    for not in [
        "<mask id=\"m\"><rect width=\"9\" height=\"9\"/></mask><rect width=\"9\" height=\"9\" mask=\"url(#m)\"/>",
        "<clipPath id=\"m\"><rect width=\"9\" height=\"9\"/></clipPath><rect width=\"9\" height=\"9\" \
         clip-path=\"url(#m)\"/>",
    ] {
        let tree = Tree::from_str(&svg(not), &options(Database::new())).unwrap();
        assert!(holds_too_much(tree.root(), 0, 0, &mut 0), "{not}");
    }
}

/// However a secret is written, it's the drawn words that are looked at.
#[test]
fn a_secret_is_found_as_its_drawn() {
    if has_no_letters() {
        return;
    }
    let holds = |inside: &str| {
        let drawn = draw(&svg(inside)).unwrap();
        // They get there whole.
        let words = serde_json::to_vec(&drawn.words).unwrap();
        let mut all = u32::try_from(words.len()).unwrap().to_be_bytes().to_vec();
        all.extend([words, drawn.png.clone()].concat());
        assert_eq!(taken_apart(&all).unwrap(), drawn);
        drawn.checked(&["th3-secret".to_owned()]) == Err(HELD_BACK.to_owned())
    };
    let letters = |text: &str, step: usize| -> String {
        let one = |(n, c): (usize, char)| {
            format!(
                "<text font-size=\"10\" x=\"{}\" y=\"10\">{c}</text>",
                n * step
            )
        };
        text.chars().enumerate().map(one).collect()
    };
    let backwards = |text: &str| -> String {
        let one = |(n, c): (usize, char)| {
            format!("<text font-size=\"10\" x=\"{}\" y=\"10\">{c}</text>", n * 6)
        };
        let all: Vec<_> = text.chars().enumerate().collect();
        all.into_iter().rev().map(one).collect()
    };
    let token = "ghp_T3st0nlyN0tReal42q8Zr";
    let key = "aB3dE5fG7hJ9kL2mN4pQ6rS8tU1vW3xY5z";
    for text in [
        format!("<text>{token}</text>"),
        "<text>ghp_T3st<tspan>0nlyN0t</tspan><tspan fill=\"red\">Real42q8Zr</tspan></text>".into(),
        "<text>&#x67;hp_T3st0nlyN0tReal42q8Zr</text>".into(),
        "<text>ghp_<![CDATA[T3st0nlyN0tReal42q8Zr]]></text>".into(),
        "<text>th3-<tspan>secret</tspan></text>".into(),
        letters(token, 6),
        letters(token, 30),
        letters("th3-secret", 30),
        letters(key, 6),
        backwards(token),
        backwards(key),
        // Drawn, these are the same to whoever reads them.
        "<text>ghp_T3st0nly&#x200B;N0tR&#xAD;eal42&#x2060;q8Zr</text>".into(),
        "<text>gh&#x200D;p_T3st0&#xFE0F;nlyN0tReal42q8Zr</text>".into(),
        "<text>th3-se&#x200B;cr&#x200D;et</text>".into(),
        "<text>th3&#xAD;-s&#x2060;ec&#xFE0F;ret</text>".into(),
    ] {
        assert!(holds(&text), "{text}");
    }
    let chart: String = [
        "Jan", "12", "Feb", "15", "Mar", "20", "Apr", "31", "May", "42", "Jun",
    ]
    .iter()
    .enumerate()
    .map(|(n, word)| {
        format!(
            "<text font-size=\"10\" x=\"{}\" y=\"10\">{word}</text>",
            n * 40
        )
    })
    .collect();
    let chart = draw(&svg(&chart)).unwrap();
    assert!(!chart.words.look_like_a_token(&[]), "a chart is no key");
}

/// What isn't drawn between its parts hides none that is.
#[test]
fn a_secret_is_found_around_what_isnt_drawn() {
    if has_no_letters() {
        return;
    }
    let parts = "<text y=\"9\">th3-</text><defs><text>no</text></defs><text y=\"70\">secret</text>";
    let why = draw(&svg(parts))
        .unwrap()
        .checked(&["th3-secret".to_owned()]);
    assert_eq!(why.unwrap_err(), HELD_BACK);
}

/// Without a font a text is left out of what's drawn, and nobody says so. What it says is looked at all
/// the same.
#[test]
fn a_secret_is_found_without_any_font() {
    let letters: String = "th3-secret"
        .chars()
        .map(|c| format!("<text>{c}</text>"))
        .collect();
    for text in [
        "<text>ghp_T3st<tspan>0nlyN0tReal</tspan>42q8Z&#x72;</text>",
        "<text>ghp_<![CDATA[T3st0nlyN0tReal42q8Zr]]></text>",
        "<text>ghp_<!-- x -->T3st0nlyN0tReal42q8Zr</text>",
        "<text>th3-se&#x200B;cr<tspan>et</tspan></text>",
        "<defs><text>th3-<tspan>secret</tspan></text></defs>",
        &letters,
    ] {
        let drawn = draw_with(Database::new(), &svg(text)).unwrap();
        let why = drawn.checked(&["th3-secret".to_owned()]).unwrap_err();
        assert_eq!(why, HELD_BACK, "{text}");
    }
}

/// The source is looked at too, but not the numbers of a shape.
#[test]
fn the_source_says_what_isnt_drawn() {
    let looks = |svg: &str| Source::new(svg, &[]).is_err();
    let shape = "M10-5h20v30C5-5Z20l30H40V50s6-7Q8-9T10-11A12";
    assert!(crate::tokens::looks_like_one(shape, &[]));
    assert!(!looks(&svg(&format!(
        "<path d=\"{shape}\"/><polygon points='{shape}'/>"
    ))));
    let token = "ghp_T3st0nlyN0tReal42q8Zr";
    for inside in [
        format!("<path d=\"{token}\"/>"),
        format!("<path d=\"M0 0\" id=\"{token}\"/>"),
        format!("<!-- {token} -->"),
        format!("<path d=\"{token}"),
    ] {
        assert!(looks(&svg(&inside)), "{inside}");
    }
}
