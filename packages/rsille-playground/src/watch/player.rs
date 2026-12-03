use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::OwnedFd,
        unix::{fs::OpenOptionsExt, net::UnixStream},
    },
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub(super) const WATCH_WIDTHS: [u16; 5] = [160, 320, 480, 640, 960];
const MAX_FRAME_PIXELS: usize = 960 * 540;

pub(super) struct Frame {
    pub width: u16,
    pub height: u16,
    pub pixels: Vec<[u8; 4]>,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) struct PlaybackTime {
    pub position_ms: u32,
    /// Zero when the source has no seekable duration.
    pub duration_ms: u32,
}

pub(super) struct VideoFrame {
    pub image: Frame,
    pub time: PlaybackTime,
}

impl VideoFrame {
    fn read(stream: &mut impl Read) -> io::Result<Option<Self>> {
        let mut header = [0; 12];
        if stream.read(&mut header[..1])? == 0 {
            return Ok(None);
        }
        stream.read_exact(&mut header[1..])?;
        let width = u16::from_be_bytes([header[0], header[1]]);
        let height = u16::from_be_bytes([header[2], header[3]]);
        let count = usize::from(width) * usize::from(height);
        if count == 0 || count > MAX_FRAME_PIXELS {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid video frame from mpv",
            ));
        }
        let mut pixels = vec![[0; 4]; count];
        stream.read_exact(pixels.as_flattened_mut())?;
        let time = PlaybackTime {
            position_ms: u32::from_be_bytes(header[4..8].try_into().unwrap()),
            duration_ms: u32::from_be_bytes(header[8..12].try_into().unwrap()),
        };
        Ok(Some(Self {
            image: Frame {
                width,
                height,
                pixels,
            },
            time,
        }))
    }
}

struct Script(PathBuf);

impl Script {
    fn create() -> io::Result<Self> {
        let path =
            std::env::temp_dir().join(format!("rsille_watch_{:016x}.lua", fastrand::u64(..)));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        let script = Self(path);
        file.write_all(include_bytes!("frames.lua"))?;
        Ok(script)
    }
}

impl Drop for Script {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub struct Source {
    path: OsString,
    online: bool,
}

impl Source {
    pub fn open(input: OsString) -> io::Result<Self> {
        if input
            .to_str()
            .is_some_and(|s| s.starts_with("https://") || s.starts_with("http://"))
        {
            let status = Command::new("yt-dlp")
                .arg("--version")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map_err(|e| {
                    io::Error::new(
                        e.kind(),
                        format!("YouTube playback needs yt-dlp on PATH: {e}"),
                    )
                })?;
            if !status.success() {
                return Err(io::Error::other("yt-dlp --version failed"));
            }
            return Ok(Self {
                path: input,
                online: true,
            });
        }
        let path = Path::new(&input);
        if !path.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "expected a local video file or YouTube URL: {}",
                    path.display()
                ),
            ));
        }
        Ok(Self {
            path: path.canonicalize()?.into_os_string(),
            online: false,
        })
    }
}

pub struct Player {
    child: Child,
    ipc: UnixStream,
    latest: Arc<Mutex<Option<VideoFrame>>>,
    reader: Option<JoinHandle<io::Result<()>>>,
    _script: Script,
}

impl Player {
    pub fn start(source: Source) -> io::Result<Self> {
        let script = Script::create()?;
        let (mut ipc, peer) = UnixStream::pair()?;
        // No event subscriptions. Only the mouse controls send commands.
        ipc.write_all(b"{\"command\":[\"disable_event\",\"all\"]}\n")?;
        ipc.set_write_timeout(Some(Duration::from_millis(20)))?;
        let mut script_arg = OsString::from("--script=");
        script_arg.push(&script.0);
        let mut cmd = Command::new("mpv");
        cmd.args(["--no-config", "--no-terminal", "--vo=null", "--input-ipc-client=fd://0"])
            .arg("--vf=lavfi=[scale=320:180:force_original_aspect_ratio=decrease:force_divisible_by=2,setsar=1]")
            .arg(script_arg);
        if source.online {
            cmd.args([
                "--ytdl=yes",
                "--script-opts=ytdl_hook-ytdl_path=yt-dlp",
                "--ytdl-format=bestvideo[height<=720]+bestaudio/best",
                "--ytdl-raw-options=no-playlist=",
            ]);
        } else {
            cmd.arg("--ytdl=no");
        }
        let mut child = cmd
            .arg("--")
            .arg(source.path)
            .stdin(OwnedFd::from(peer))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                io::Error::new(
                    e.kind(),
                    format!("could not start mpv (install mpv on PATH): {e}"),
                )
            })?;
        let mut pipe = child.stdout.take().expect("piped stdout");
        let latest = Arc::new(Mutex::new(None));
        let slot = Arc::clone(&latest);
        let reader = thread::spawn(move || {
            while let Some(frame) = VideoFrame::read(&mut pipe)? {
                *slot.lock().unwrap() = Some(frame);
            }
            Ok(())
        });
        Ok(Self {
            child,
            ipc,
            latest,
            reader: Some(reader),
            _script: script,
        })
    }

    pub fn frame(&self) -> Option<VideoFrame> {
        self.latest.lock().unwrap().take()
    }

    pub fn status(&mut self) -> io::Result<Option<ExitStatus>> {
        if self.reader.as_ref().is_some_and(|r| r.is_finished()) {
            self.reader
                .take()
                .unwrap()
                .join()
                .map_err(|_| io::Error::other("mpv frame reader stopped"))??;
        }
        self.child.try_wait()
    }

    pub fn control(&mut self, command: &[u8]) {
        let _ = self.ipc.write_all(command);
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.control(b"quit\n");
        let until = Instant::now() + Duration::from_millis(500);
        while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < until {
            thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_pipe_distinguishes_eof_from_invalid_or_truncated_frames() {
        let mut valid = &[0, 1, 0, 1, 0, 0, 1, 244, 0, 0, 3, 232, 200, 13, 10, 255][..];
        let frame = VideoFrame::read(&mut valid).unwrap().unwrap();
        assert_eq!(frame.image.pixels, [[200, 13, 10, 255]]);
        assert_eq!(
            frame.time,
            PlaybackTime {
                position_ms: 500,
                duration_ms: 1000
            }
        );
        assert!(VideoFrame::read(&mut valid).unwrap().is_none());
        for mut bytes in [
            &[0, 1][..],
            &[0, 1, 0, 1, 200],
            &[0; 12],
            &[255; 12],
            &[0, 1, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 200],
        ] {
            assert!(VideoFrame::read(&mut bytes).is_err());
        }
    }
}
