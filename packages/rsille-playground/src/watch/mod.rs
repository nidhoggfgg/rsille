use std::{ffi::OsString, io};

#[cfg(unix)]
mod overlay;
#[cfg(unix)]
mod player;
#[cfg(unix)]
mod toolbar;

#[cfg(unix)]
pub fn run(input: OsString) -> io::Result<()> {
    use rsille_overlay::{RasterBackend, Session};
    use std::time::Duration;
    let source = player::Source::open(input)?;
    let raster = RasterBackend::Kitty
        .negotiate_inline(None, Duration::from_millis(500))
        .map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("watch needs a Kitty graphics terminal such as kitty or Ghostty: {e}"),
            )
        })?;
    let mut video = overlay::Video::new(player::Player::start(source)?)?;
    Session::new()
        .name("rsille watch")
        .mouse(true)
        .shell_events(false)
        .restore_text(false)
        .prioritize_child_io(true)
        .raster_session(raster)
        .run(&mut video)?;
    if let Some(error) = video.error {
        return Err(error);
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn run(_: OsString) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "the watch prototype requires macOS or Linux",
    ))
}
