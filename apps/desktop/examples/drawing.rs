//! `drawing <fixture>`: what a frame of the chat costs, without a window
//! (docs/benchmarks/README.md, "Drawing without a window"). `drawing lines` does only the
//! lines on a panel, and `drawing page` only writing in a doc, which need no fixture.
//! `drawing ball <folder>` puts pictures of all an agent's ball does there, and with a
//! fixture after it those of a job's page, and what a frame of that costs. `drawing ai <folder>
//! <fixture>` does the same for the message field that asks an agent, and `drawing fields
//! <folder> <fixture>` puts pictures of every other message field there. `drawing beside
//! <folder>` puts pictures of who's in a channel there, agents and people, `drawing work
//! <folder>` those of an agent at work, from the order to the result, or `<folder> <made>` with
//! `made-1.png` and `made-2.png` from there as what it made, and `drawing card <folder>` of
//! what grows from the chat into a page beside it, and goes back.
//! `drawing gifs <fixture>` says what a chat full of GIFs costs, and adds them to the fixture.

fn main() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let fixture = args.next().ok_or("which fixture?")?;
    match fixture.to_str() {
        Some("lines") => yapp_gpui::drawing_bench::lines::run(),
        Some("page") => yapp_gpui::drawing_bench::page::run(),
        Some("ball") => {
            let folder = args.next().ok_or("which folder?")?;
            let chat = args.next();
            yapp_gpui::drawing_bench::ball::run(folder.as_ref(), chat.as_ref().map(AsRef::as_ref))
        }
        Some("ai") => {
            let folder = args.next().ok_or("which folder?")?;
            let chat = args.next().ok_or("which fixture?")?;
            yapp_gpui::drawing_bench::ai::run(folder.as_ref(), chat.as_ref())
        }
        Some("fields") => {
            let folder = args.next().ok_or("which folder?")?;
            let chat = args.next().ok_or("which fixture?")?;
            yapp_gpui::drawing_bench::fields::run(folder.as_ref(), chat.as_ref())
        }
        Some("card") => {
            let folder = args.next().ok_or("which folder?")?;
            yapp_gpui::drawing_bench::card::run(folder.as_ref())
        }
        Some("beside") => {
            let folder = args.next().ok_or("which folder?")?;
            yapp_gpui::drawing_bench::beside::run(folder.as_ref())
        }
        Some("gifs") => {
            let chat = args.next().ok_or("which fixture?")?;
            yapp_gpui::drawing_bench::gifs::run(chat.as_ref())
        }
        Some("sends") => {
            let folder = args.next().ok_or("which folder?")?;
            let chat = args.next().ok_or("which fixture?")?;
            yapp_gpui::drawing_bench::sends::run(folder.as_ref(), chat.as_ref())
        }
        Some("work") => {
            let folder = args.next().ok_or("which folder?")?;
            let made = args.next();
            yapp_gpui::drawing_bench::work::run(folder.as_ref(), made.as_ref().map(AsRef::as_ref))
        }
        _ => yapp_gpui::drawing_bench::run(fixture.as_ref()),
    }
}
