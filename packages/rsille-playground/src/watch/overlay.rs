use super::player::{Frame, Player};
use rsille::render::{area::Area, raster_output::KittyImage};
use rsille_overlay::{Context, MouseKind, Overlay, Pointer};
use std::{
    io::{self, Write},
    time::{Duration, Instant},
};

impl Frame {
    fn message(text: &str) -> Self {
        let width = 8 * text.len() as u16 + 8;
        let height = 20;
        let mut pixels = vec![[24, 29, 36, 255]; usize::from(width * height)];
        for (i, c) in text.chars().enumerate() {
            let Some(glyph) = unifont::get_glyph(c) else {
                continue;
            };
            for y in 0..16 {
                for x in 0..8 {
                    if glyph.get_pixel(x, y) {
                        pixels[(y + 2) * usize::from(width) + 4 + i * 8 + x] = [235, 237, 239, 255];
                    }
                }
            }
        }
        Self {
            width,
            height,
            pixels,
        }
    }

    fn area(&self, cx: &Context<'_>) -> Area {
        let cols = f32::from(self.width) / f32::from(cx.cell.width.max(1));
        let rows = f32::from(self.height) / f32::from(cx.cell.height.max(1));
        let scale = 1.0_f32
            .min(f32::from((cx.cols / 2).max(1)) / cols)
            .min(f32::from((cx.rows / 2).max(1)) / rows);
        let w = (cols * scale).ceil() as u16;
        let h = (rows * scale).ceil() as u16;
        Area::new((cx.cols.saturating_sub(w), 0).into(), (w, h).into())
    }
}

pub(super) struct Video {
    player: Option<Player>,
    frame: Option<Frame>,
    playing: bool,
    image: KittyImage,
    painted: Option<Area>,
    upload: bool,
    next_frame: Instant,
    pub error: Option<io::Error>,
}

impl Video {
    pub fn new(player: Player) -> io::Result<Self> {
        Ok(Self {
            player: Some(player),
            frame: Some(Frame::message("Opening video...")),
            playing: false,
            image: KittyImage::new()?,
            painted: None,
            upload: true,
            next_frame: Instant::now(),
            error: None,
        })
    }

    fn refresh(&mut self) {
        let Some(player) = self.player.as_mut() else {
            return;
        };
        if let Some(frame) = player.frame() {
            self.frame = Some(frame);
            self.playing = true;
            self.upload = true;
        }
        self.error = match player.status() {
            Ok(None) => return,
            Ok(Some(status)) if status.success() && self.playing => None,
            Ok(Some(status)) => Some(io::Error::other(format!("mpv could not play this video ({status}); try opening the source with mpv directly"))),
            Err(error) => Some(error),
        };
        self.player.take();
        self.playing = false;
        self.frame = self
            .error
            .as_ref()
            .map(|_| Frame::message("Video failed - check mpv"));
        self.upload = true;
    }
}

impl Overlay for Video {
    fn draw(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) -> io::Result<()> {
        if cx.now >= self.next_frame {
            self.refresh();
            self.next_frame = cx.now + Duration::from_micros(66_667);
        }
        let Some(frame) = &self.frame else {
            if self.upload {
                self.image.delete(out)?;
                self.upload = false;
                self.painted = None;
            }
            return Ok(());
        };
        let area = frame.area(cx);
        if self.upload || self.painted != Some(area) {
            write!(out, "\x1b[1;{}H", area.x() + 1)?;
            if self.upload {
                self.image.draw_sized(
                    out,
                    (frame.width, frame.height).into(),
                    &frame.pixels,
                    1_000_000,
                    Some(area.size()),
                )?;
            } else {
                self.image.place_sized(out, 1_000_000, area.size())?;
            }
            self.upload = false;
            self.painted = Some(area);
        }
        Ok(())
    }

    fn hide(&mut self, _: &mut Context<'_>, out: &mut Vec<u8>) {
        if self.painted.take().is_some() {
            self.image.delete(out).expect("Vec write");
            self.upload = true;
        }
    }

    fn invalidate(&mut self) {
        self.upload = true;
    }

    fn invalidate_placements(&mut self) {
        self.painted = None;
    }

    fn cleanup(&self, out: &mut Vec<u8>) {
        self.image.delete(out).expect("Vec write");
    }

    fn wake_at(&mut self, _: Instant) -> Option<Instant> {
        self.player.as_ref().map(|_| self.next_frame)
    }

    fn hit(&self, pointer: &Pointer) -> bool {
        self.playing
            && matches!(pointer.kind, MouseKind::LeftPress | MouseKind::RightPress)
            && self.painted.is_some_and(|a| {
                pointer.col > a.x()
                    && pointer.col <= a.x() + a.width()
                    && pointer.row > a.y()
                    && pointer.row <= a.y() + a.height()
            })
    }

    fn pointer(&mut self, pointer: Pointer) {
        if let Some(player) = self.player.as_mut() {
            match pointer.kind {
                MouseKind::LeftPress => player.control(b"cycle pause\n"),
                MouseKind::RightPress => player.control(b"seek -10 relative+exact\n"),
                _ => {}
            }
        }
    }
}
