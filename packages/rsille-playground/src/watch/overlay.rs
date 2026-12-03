use super::player::{Frame, PlaybackTime, Player, WATCH_WIDTHS};
use super::toolbar::{Action, Toolbar};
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

    fn area(&self, cx: &Context<'_>, video_width: Option<u16>) -> Option<Area> {
        let top = u16::from(video_width.is_some());
        if cx.cols == 0 || cx.rows <= top {
            return None;
        }
        let target = f32::from(video_width.unwrap_or(self.width));
        let scale = if video_width.is_some() {
            (target / f32::from(self.width)).min(target * 9.0 / 16.0 / f32::from(self.height))
        } else {
            1.0
        };
        let cols = f32::from(self.width) / f32::from(cx.cell.width.max(1));
        let rows = f32::from(self.height) / f32::from(cx.cell.height.max(1));
        let fraction = video_width.map_or(1.0, |w| (f32::from(w) / 640.0).min(1.0));
        let scale = scale
            .min((f32::from(cx.cols) * fraction).max(1.0) / cols)
            .min((f32::from(cx.rows - top) * fraction).max(1.0) / rows);
        let w = ((cols * scale).ceil() as u16).clamp(1, cx.cols);
        let h = ((rows * scale).ceil() as u16).clamp(1, cx.rows - top);
        Some(Area::new((cx.cols - w, top).into(), (w, h).into()))
    }
}

struct Sprite {
    image: KittyImage,
    area: Option<Area>,
    resident: bool,
    reposition: bool,
}

impl Sprite {
    fn new() -> io::Result<Self> {
        Ok(Self {
            image: KittyImage::new()?,
            area: None,
            resident: false,
            reposition: false,
        })
    }

    fn draw(&mut self, frame: &Frame, area: Area, out: &mut Vec<u8>) -> io::Result<()> {
        if self.resident && !self.reposition && self.area == Some(area) {
            return Ok(());
        }
        write!(out, "\x1b[{};{}H", area.y() + 1, area.x() + 1)?;
        if self.resident {
            self.image.place_sized(out, 1_000_000, area.size())?;
        } else {
            self.image.draw_sized(
                out,
                (frame.width, frame.height).into(),
                &frame.pixels,
                1_000_000,
                Some(area.size()),
            )?;
            self.resident = true;
        }
        self.area = Some(area);
        self.reposition = false;
        Ok(())
    }

    fn clear(&mut self, out: &mut Vec<u8>) {
        if self.area.is_some() {
            self.image.delete(out).expect("Vec write");
        }
        self.area = None;
        self.resident = false;
    }

    fn column_at(&self, p: &Pointer) -> Option<u16> {
        let area = self.area?;
        let x = p.col.checked_sub(1)?.checked_sub(area.x())?;
        let y = p.row.checked_sub(1)?.checked_sub(area.y())?;
        area.is_inside(x, y).then_some(x)
    }
}

pub(super) struct Video {
    player: Option<Player>,
    frame: Option<Frame>,
    playing: bool,
    picture: Sprite,
    toolbar: Sprite,
    controls: Toolbar,
    time: PlaybackTime,
    toolbar_frame: Frame,
    zoom: usize,
    folded: bool,
    next_frame: Instant,
    pub error: Option<io::Error>,
}

impl Video {
    pub fn new(player: Player) -> io::Result<Self> {
        Ok(Self {
            player: Some(player),
            frame: Some(Frame::message("Opening video...")),
            playing: false,
            picture: Sprite::new()?,
            toolbar: Sprite::new()?,
            controls: Toolbar::new(),
            time: PlaybackTime::default(),
            toolbar_frame: Frame::message(""),
            zoom: 1,
            folded: false,
            next_frame: Instant::now(),
            error: None,
        })
    }

    fn refresh(&mut self) {
        let Some(player) = self.player.as_mut() else {
            return;
        };
        if let Some(frame) = player.frame() {
            self.time = frame.time;
            self.frame = Some(frame.image);
            self.playing = true;
            self.picture.resident = false;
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
        self.picture.resident = false;
    }
    fn apply(&mut self, action: Action) {
        let Some(player) = self.player.as_mut() else {
            return;
        };
        match action {
            Action::Seek(ms) => {
                player.control(
                    format!("seek {:.3} absolute+exact\n", f64::from(ms) / 1000.0).as_bytes(),
                );
                return;
            }
            Action::Smaller if self.zoom > 0 => self.zoom -= 1,
            Action::Larger if self.zoom + 1 < WATCH_WIDTHS.len() => self.zoom += 1,
            Action::Fold => self.folded = !self.folded,
            _ => return,
        }
        let width = if self.folded {
            0
        } else {
            WATCH_WIDTHS[self.zoom]
        };
        player.control(format!("script-message rsille-watch-size {width}\n").as_bytes());
        self.next_frame = Instant::now();
    }
}

impl Overlay for Video {
    fn draw(&mut self, cx: &mut Context<'_>, out: &mut Vec<u8>) -> io::Result<()> {
        if cx.now >= self.next_frame {
            self.refresh();
            self.next_frame = cx.now + Duration::from_micros(66_667);
        }
        let picture_area = self
            .frame
            .as_ref()
            .and_then(|frame| frame.area(cx, self.playing.then(|| WATCH_WIDTHS[self.zoom])));
        if self.playing && cx.cols > 0 && cx.rows > 0 {
            let area = Toolbar::area(cx.cols, picture_area.map_or(0, |a| a.width()), self.folded);
            if let Some(bitmap) = self.controls.render(area.width(), self.folded, self.time)? {
                self.toolbar_frame = bitmap;
                self.toolbar.resident = false;
            }
            self.toolbar.draw(&self.toolbar_frame, area, out)?;
            while let Ok(action) = self.controls.actions.try_recv() {
                self.apply(action);
            }
        } else {
            self.toolbar.clear(out);
        }
        if !(self.folded && self.playing) {
            if let (Some(frame), Some(area)) = (&self.frame, picture_area) {
                return self.picture.draw(frame, area, out);
            }
        }
        self.picture.clear(out);
        Ok(())
    }

    fn hide(&mut self, _: &mut Context<'_>, out: &mut Vec<u8>) {
        self.picture.clear(out);
        self.toolbar.clear(out);
    }

    fn invalidate(&mut self) {
        self.picture.resident = false;
        self.toolbar.resident = false;
    }

    fn invalidate_placements(&mut self) {
        self.picture.reposition = true;
        self.toolbar.reposition = true;
    }

    fn cleanup(&self, out: &mut Vec<u8>) {
        self.picture.image.delete(out).expect("Vec write");
        self.toolbar.image.delete(out).expect("Vec write");
    }

    fn wake_at(&mut self, _: Instant) -> Option<Instant> {
        (self.player.is_some() && !self.folded).then_some(self.next_frame)
    }

    fn hit(&self, pointer: &Pointer) -> bool {
        self.playing
            && ((pointer.kind == MouseKind::LeftPress && self.toolbar.column_at(pointer).is_some())
                || (matches!(pointer.kind, MouseKind::LeftPress | MouseKind::RightPress)
                    && self.picture.column_at(pointer).is_some()))
    }

    fn pointer(&mut self, pointer: Pointer) {
        let Some(player) = self.player.as_mut() else {
            return;
        };
        if self.controls.pointer(pointer, self.toolbar.area) {
            self.next_frame = Instant::now();
            return;
        }
        if self.picture.column_at(&pointer).is_some() {
            match pointer.kind {
                MouseKind::LeftPress => player.control(b"cycle pause\n"),
                MouseKind::RightPress => player.control(b"seek -10 relative+exact\n"),
                _ => {}
            }
        }
    }
    fn pointer_reset(&mut self) {
        self.controls.cancel();
    }

    fn resized(&mut self, _: u16, _: u16) {
        self.controls.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsille_overlay::{CellPixels, Graphics};

    #[test]
    fn zoom_keeps_the_same_placement_when_the_sharper_frame_arrives() {
        let now = Instant::now();
        let mut cx = Context {
            now,
            epoch: now,
            cols: 120,
            rows: 40,
            cell: CellPixels {
                width: 10,
                height: 20,
            },
            graphics: Graphics::Kitty,
            alternate: false,
            screen: &mut None,
        };
        let mut frame = Frame {
            width: 320,
            height: 180,
            pixels: vec![],
        };
        let enlarged = frame.area(&cx, Some(960)).unwrap();
        assert_eq!(enlarged, Area::new((24, 1).into(), (96, 27).into()));
        frame.width = 960;
        frame.height = 540;
        assert_eq!(frame.area(&cx, Some(960)), Some(enlarged));

        cx.cols = 10;
        cx.rows = 2;
        let small = frame.area(&cx, Some(960)).unwrap();
        assert_eq!(small.height(), 1);
        assert_eq!(small.x() + small.width(), cx.cols);
        cx.rows = 1;
        assert_eq!(frame.area(&cx, Some(960)), None);
    }
}
