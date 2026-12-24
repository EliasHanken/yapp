//! `clean <video> <new file>`: a video without its hidden notes, to look at with other tools.

use std::fs::File;

use yapp_video_file::Video;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut paths = std::env::args_os().skip(1);
    let (Some(from), Some(to), None) = (paths.next(), paths.next(), paths.next()) else {
        return Err("clean <video> <new file>".into());
    };
    let mut file = File::open(from)?;
    let video = Video::read(&mut file)?;
    // One that's there is never written over.
    video.write(&mut file, &mut File::create_new(to)?)?;
    Ok(())
}
