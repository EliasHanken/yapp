//! `yapp-play-pack GAME FILE`: builds the Play box game in the folder GAME into FILE.

use std::path::Path;

use anyhow::bail;

fn main() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [folder, file] = &args[..] else {
        bail!("usage: yapp-play-pack GAME FILE");
    };
    let bytes = yapp_play_pack::pack(Path::new(folder))?;
    std::fs::write(file, &bytes)?;
    println!("{} KB", bytes.len().div_ceil(1024));
    Ok(())
}
