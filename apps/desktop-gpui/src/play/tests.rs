//! Playing a game from a file. No test starts the real box here; its own are in `apps/play`.

use super::*;

/// With programs in the box's place that this system surely has.
#[cfg(unix)]
mod dialog;

const NOTE: &str = r#"
    name = "Pong"
    maker = "YAPP"
    version = "1"
    licence = "MIT"
    play = "0.1"
    ticks = 30
    [[controls]]
    name = "Up"
    keys = ["up", "w"]
    [[controls]]
    name = "Start"
    keys = ["space"]
"#;

/// Play Pong in a box that starts and then says nothing.
pub(crate) fn pretend(s: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
    cx.set_global(PlayBox("/bin/cat".into()));
    let game = Game {
        note: Note::read(NOTE.as_bytes()).unwrap(),
        rules: vec![],
        screen: vec![],
    };
    s.play_alone(game, window, cx);
    // What this program does is no news of a game.
    let dialog = s.modal_view::<PlayDialog>(ModalKind::Play).expect("open");
    dialog.update(cx, |dialog, _| dialog._hearing = Task::ready(()));
}

#[test]
fn a_file_that_isnt_a_game_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("game");
    assert!(load(&file).unwrap_err().contains("Couldn't read"));
    std::fs::write(&file, "hello").unwrap();
    assert!(load(&file).unwrap_err().contains("isn't a game"));
    let large = std::fs::File::create(&file).unwrap();
    large.set_len(RULES.max_bytes + 1).unwrap();
    assert!(load(&file).unwrap_err().contains("larger"));
}
