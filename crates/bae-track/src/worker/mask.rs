//! Track Mask (AE: Animation ▸ Track Mask, the Tracker panel's Method and
//! Track Selected Masks): the image inside each selected mask is laid over every
//! other frame by the transform the chosen method allows, and the mask path moves
//! with it. It is compared with a frame of not long ago, which it still looks like, and
//! with the frame the mask was made on: by the first alone what each step is off by would
//! add up, and what was hidden for a while would be gone for good.

use super::*;
use crate::align::{Cells, Fit, Freedom, Picture, Piece, bounds, growth, point};
use crate::shrink::Area;
use bae_anim::glam::DMat3;
use bae_model::BezierPath;
use std::collections::VecDeque;

/// AE's two face-tracking Methods, after the others in its popup; BAE lists
/// them greyed (they need a face landmark model).
pub const FACE_METHODS: [&str; 2] = [
    "Face Tracking (Outline Only)",
    "Face Tracking (Detailed Features)",
];

/// The Tracker panel's Method for masks (AE's order; AE's two face-tracking
/// methods are not offered).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MaskMethod {
    Position,
    PositionRotation,
    #[default]
    PositionScaleRotation,
    PositionScaleRotationSkew,
    Perspective,
}

impl MaskMethod {
    pub const ALL: [(MaskMethod, &'static str); 5] = [
        (MaskMethod::Position, "Position"),
        (MaskMethod::PositionRotation, "Position & Rotation"),
        (
            MaskMethod::PositionScaleRotation,
            "Position, Scale & Rotation",
        ),
        (
            MaskMethod::PositionScaleRotationSkew,
            "Position, Scale, Rotation & Skew",
        ),
        (MaskMethod::Perspective, "Perspective"),
    ];

    fn freedom(self) -> Freedom {
        match self {
            MaskMethod::Position => Freedom::Move,
            MaskMethod::PositionRotation => Freedom::Turn,
            MaskMethod::PositionScaleRotation => Freedom::Scale,
            MaskMethod::PositionScaleRotationSkew => Freedom::Skew,
            MaskMethod::Perspective => Freedom::Perspective,
        }
    }
}

/// The `attr.set_many` edits that key the tracked mask paths.
pub fn keys(
    stage: &Stage,
    frames: &[(Time, Vec<(PrimPath, BezierPath)>)],
) -> Vec<serde_json::Value> {
    frames
        .iter()
        .flat_map(|(t, paths)| {
            paths.iter().map(move |(m, path)| {
                serde_json::json!({"path": m, "attr": "path", "time": query::to_key_time(stage, m, *t),
                       "value": Value::Bezier(path.clone().into())})
            })
        })
        .collect()
}

/// Adds a frame to those found, or puts it in the place of the one there was.
pub fn keep(
    frames: &mut Vec<(Time, Vec<(PrimPath, BezierPath)>)>,
    time: Time,
    paths: Vec<(PrimPath, BezierPath)>,
) {
    match frames.iter().rposition(|(t, _)| *t == time) {
        Some(i) => frames[i].1 = paths,
        None => frames.push((time, paths)),
    }
}

/// `path` moved by `warp`: its vertices, and its tangent handles as points.
fn moved(path: &BezierPath, warp: &DMat3) -> BezierPath {
    let mut out = path.clone();
    for (i, v) in path.vertices.iter().enumerate() {
        let v = DVec2::from(*v);
        let nv = point(warp, v);
        out.vertices[i] = nv.to_array();
        if let Some(t) = path.in_tangents.get(i) {
            out.in_tangents[i] = (point(warp, v + DVec2::from(*t)) - nv).to_array();
        }
        if let Some(t) = path.out_tangents.get(i) {
            out.out_tangents[i] = (point(warp, v + DVec2::from(*t)) - nv).to_array();
        }
    }
    out
}

/// Points along `path`, closed.
fn outline(path: &BezierPath) -> Vec<DVec2> {
    let n = path.vertices.len();
    let mut points = Vec::new();
    for i in 0..n {
        let next = (i + 1) % n;
        let [a, d] = [i, next].map(|i| DVec2::from(path.vertices[i]));
        let out = path.out_tangents.get(i).copied().unwrap_or_default();
        let back = path.in_tangents.get(next).copied().unwrap_or_default();
        points.push(a);
        if out == [0.0; 2] && back == [0.0; 2] {
            continue;
        }
        let (b, c) = (a + DVec2::from(out), d + DVec2::from(back));
        points.extend((1..8).map(|k| {
            let t = f64::from(k) / 8.0;
            let u = 1.0 - t;
            a * (u * u * u) + b * (3.0 * u * u * t) + c * (3.0 * u * t * t) + d * (t * t * t)
        }));
    }
    points
}

/// What a mask is compared with.
struct Anchor {
    piece: Piece,
    /// From where the mask began to where it was in this picture,
    began: DMat3,
    /// how many pixels that may be off,
    off: f64,
    /// and how much of the mask the piece is.
    whole: f64,
}

/// A mask underway.
struct Followed {
    path: BezierPath,
    outline: Vec<DVec2>,
    freedom: Freedom,
    first: Anchor,
    /// It as it was not long ago, when it no longer looks as it began.
    recent: Option<Anchor>,
    /// The picture it was last seen in.
    last: Picture,
    /// Frames since each of its parts last did not move with it.
    along: [u8; 64],
    /// From where it began to where it is.
    moved: DMat3,
    /// How far its middle goes in a frame, and went in the last ones.
    velocity: DVec2,
    way: VecDeque<DVec2>,
    /// Frames since it was last seen.
    lost: u32,
}

/// Where a mask was found in a picture.
struct Found {
    moved: DMat3,
    /// How much alike it is, up to 1, and how many pixels it may be off.
    alike: f64,
    off: f64,
    /// The share of what it was recently that still fits; 0 when that was of no help.
    fits: f64,
    /// The parts that look as they began.
    again: Cells,
}

/// Where a mask is in a frame.
struct Place {
    moved: DMat3,
    /// How sure that is, up to 100; 0: it is not seen, and goes on as it went.
    sure: f64,
}

/// A piece of which all fits is off by about this much of its size, and by the more the less
/// of it does (measured on filmed clips): by the square of that.
const OFF: f64 = 0.0012;
/// From one frame to another soon after, by half as much.
const STEP: f64 = 0.5 * OFF;
/// Less alike than this, or with fewer of its tiles in place, a mask is not recognized;
/// with fewer still where those are more alike.
const KNOWN: [[f64; 2]; 2] = [[0.75, 0.35], [0.82, 0.25]];
/// The same where it is far from where it should be: a plain place looks like many others.
const JUMPED: [[f64; 2]; 1] = [[0.88, 0.6]];
/// The same for what it was recently,
const RECENT: [[f64; 2]; 1] = [[0.8, 0.4]];
/// and where how it began says so too.
const BACKED: [[f64; 2]; 1] = [[0.7, 0.3]];
/// The same for how it began, close to where it is by what it was recently, and at some
/// distance.
const BEGAN: [[f64; 2]; 1] = [[0.7, 0.2]];
const SURELY: [[f64; 2]; 1] = [[0.8, 0.65]];
/// With less of what it was recently in place, it is time for a new picture of it.
const CHANGED: f64 = 0.8;
/// With less of the mask left, something covers it.
const COVERED: f64 = 0.25;
/// A part that moved with it for so many frames belongs to it again.
const AGAIN: u8 = 8;
/// How far off a mask is looked for at most, in pixels, when it was not seen for long.
const FAR: f64 = 200.0;

impl Followed {
    fn new(path: &BezierPath, freedom: Freedom, picture: Picture) -> Option<Self> {
        let outline = outline(path);
        let first = Anchor {
            piece: Piece::new(&picture, &outline, 0, freedom)?,
            began: DMat3::IDENTITY,
            off: 0.0,
            whole: 1.0,
        };
        Some(Self {
            path: path.clone(),
            outline,
            freedom,
            first,
            recent: None,
            last: picture,
            along: [AGAIN; 64],
            moved: DMat3::IDENTITY,
            velocity: DVec2::ZERO,
            way: VecDeque::new(),
            lost: 0,
        })
    }

    fn middle(&self) -> DVec2 {
        let (lo, hi) = bounds(&self.outline);
        (lo + hi) * 0.5
    }

    fn outline_at(&self, moved: &DMat3) -> Vec<DVec2> {
        self.outline.iter().map(|p| point(moved, *p)).collect()
    }

    /// The longer side of what it takes up by `moved`.
    fn long(&self, moved: &DMat3) -> f64 {
        let (lo, hi) = bounds(&self.outline_at(moved));
        (hi - lo).max_element()
    }

    /// Where it should be in the next frame, and how far from there it may be.
    fn expected(&self) -> (DMat3, f64) {
        let mut way = self.velocity;
        if self.lost > 0 && !self.way.is_empty() {
            way = self.way.iter().sum::<DVec2>() / self.way.len() as f64;
        }
        let moved = DMat3::from_translation(way) * self.moved;
        let near = 0.25 * self.long(&moved) + 24.0;
        let far = near + 12.0 * f64::from(self.lost);
        (moved, far.min(FAR.max(near)))
    }

    /// How far from each other the two put its middle.
    fn apart(&self, a: &DMat3, b: &DMat3) -> f64 {
        point(a, self.middle()).distance(point(b, self.middle()))
    }

    /// Follows it to `picture`: by what it was recently, from which it does not slip, and by
    /// how it began, by which nothing adds up. The one that is surer counts.
    fn go_on(&self, picture: &Picture, expected: DMat3) -> Option<Found> {
        let long = self.long(&self.moved);
        let off = |of: f64, share: f64| of * long / share.max(0.05).powi(2);
        let near = |fit: &Fit, by: f64| self.apart(&fit.warp, &expected) < by * long + 4.0;
        let began = |found: Fit| Found {
            moved: found.warp,
            alike: found.alike,
            off: off(OFF, found.share),
            fits: 0.0,
            again: found.firm,
        };
        let Some(recent) = &self.recent else {
            let fit = self.first.look(picture, expected)?;
            if alike(&fit, &RECENT) && near(&fit, 0.12) {
                return Some(Found {
                    off: off(STEP, fit.share),
                    fits: fit.share,
                    again: 0,
                    ..began(fit)
                });
            }
            return (alike(&fit, &KNOWN) && near(&fit, 0.03)).then(|| began(fit));
        };
        let now = recent.look(picture, expected).filter(|fit| {
            let enough = alike(fit, &RECENT) && fit.share * recent.whole > 0.2;
            let backed = || alike(fit, &BACKED) && near(fit, 0.06) && self.backs(picture, fit);
            enough && near(fit, 0.12) || backed()
        });
        let Some(now) = now else {
            let first = self.first.look(picture, expected);
            let first = first.filter(|fit| alike(fit, &KNOWN) && near(fit, 0.03));
            return first.map(began);
        };
        let mut found = Found {
            moved: now.warp,
            alike: now.alike,
            off: recent.off + off(STEP, now.share * recent.whole),
            fits: now.share,
            again: 0,
        };
        let Some(first) = self.first.settle(picture, now.warp) else {
            return Some(found);
        };
        let (apart, by_first) = (self.apart(&first.warp, &now.warp), off(OFF, first.share));
        let same = alike(&first, &BEGAN) && apart < 2.0 * (found.off + by_first) + 1.0;
        if same || alike(&first, &SURELY) && apart < 0.12 * long {
            // (What the first is off by is much the same from frame to frame: where the other
            // is surer it makes nothing better.)
            let part = (1.0 - by_first / found.off).max(0.0);
            let of = |warp: DMat3, part: f64| warp * (part / warp.z_axis.z);
            found.moved = of(now.warp, 1.0 - part) + of(first.warp, part);
            found.off = (1.0 - part) * found.off + part * by_first;
            found.alike = now.alike.max(first.alike);
            if self.apart(&first.warp, &found.moved) < 0.01 * long + 1.0 {
                found.again = first.firm;
            }
        }
        Some(found)
    }

    /// Whether how it began, though little of that is left, is where `fit` has it.
    fn backs(&self, picture: &Picture, fit: &Fit) -> bool {
        let first = self.first.settle(picture, fit.warp);
        first.is_some_and(|first| alike(&first, &[[0.5, 0.15]]) && self.same(&first, fit))
    }

    /// Whether the two are at the very same place.
    fn same(&self, a: &Fit, b: &Fit) -> bool {
        self.apart(&a.warp, &b.warp) < 0.006 * self.long(&b.warp) + 0.6
    }

    /// Looks for it where it jumped, or comes back from behind something.
    fn find(&self, picture: &Picture, expected: DMat3, reach: f64) -> Option<Found> {
        let (long, lost) = (self.long(&self.moved), f64::from(self.lost));
        let near = 0.03 * long + 3.0 + 3.0 * lost;
        let most = 1.0 / (0.85 - 0.02 * lost.min(20.0));
        // With how good it is.
        let judged = |mut fit: Fit, by: &Anchor, backed: bool| {
            fit.share *= (1.5 * by.whole).min(1.0);
            let grown = growth(&fit.warp, self.middle()) / growth(&self.moved, self.middle());
            let close = self.apart(&fit.warp, &expected) < near;
            let is_it = alike(&fit, &JUMPED) || close && (backed || alike(&fit, &KNOWN));
            let found = Found {
                moved: fit.warp,
                alike: fit.alike,
                off: by.off + OFF * long / fit.share.max(0.05).powi(2),
                fits: 0.0,
                again: fit.firm,
            };
            let good = is_it && (1.0 / most..most).contains(&grown);
            good.then_some((fit.alike * fit.share, found))
        };
        let first = self.first.find(picture, expected, reach);
        let by_first = first.and_then(|fit| judged(fit, &self.first, false));
        if let Some((good, _)) = &by_first
            && *good > 0.6
        {
            return by_first.map(|(_, found)| found);
        }
        let by_recent = self.recent.as_ref().and_then(|recent| {
            let mut fit = recent.find(picture, expected, reach)?;
            fit.firm = 0;
            // Looked for apart from each other, the two are at the same place.
            let backed = alike(&fit, &[[0.7, 0.15]])
                && first.is_some_and(|first| first.alike > 0.4 && self.same(&first, &fit));
            judged(fit, recent, backed)
        });
        let found = by_first.into_iter().chain(by_recent);
        let best = found.max_by(|a, b| a.0.total_cmp(&b.0));
        best.map(|(_, found)| found)
    }

    /// Where it is in the next frame, by what `picture` shows around where it should be.
    fn follow(&mut self, picture: Option<Picture>) -> Place {
        let (expected, reach) = self.expected();
        let seen = picture.and_then(|picture| {
            let on = match self.lost {
                0 => self.go_on(&picture, expected),
                _ => None,
            };
            let found = on.or_else(|| self.find(&picture, expected, reach))?;
            Some((found, picture))
        });
        let Some((found, picture)) = seen else {
            self.moved = expected;
            self.lost += 1;
            return Place {
                moved: expected,
                sure: 0.0,
            };
        };
        self.renew(&picture, &found);
        let middle = self.middle();
        let way = point(&found.moved, middle) - point(&self.moved, middle);
        let faster = way / f64::from(1 + self.lost) - self.velocity;
        let long = self.long(&found.moved);
        // One jump does not make it fast.
        self.velocity += faster.clamp_length_max(0.04 * long + 2.0);
        self.way.push_back(self.velocity);
        if self.way.len() > 8 {
            self.way.pop_front();
        }
        self.moved = found.moved;
        self.lost = 0;
        self.last = picture;
        let sure = 100.0 * found.alike.clamp(0.0, 1.0) / (1.0 + 20.0 * found.off / long);
        Place {
            moved: found.moved,
            sure: sure.max(1.0),
        }
    }

    /// The parts of it that did not move with it lately.
    fn strange(&self) -> Cells {
        let parts = self.along.iter().enumerate();
        parts.fold(0, |all, (i, n)| all | (u64::from(*n < AGAIN) << i))
    }

    /// Takes a new picture of it from `picture` when it has changed, without what does not
    /// move with it: that is something in front, or a light that slides over it.
    fn renew(&mut self, picture: &Picture, found: &Found) {
        for (i, along) in self.along.iter_mut().enumerate() {
            let again = (found.again >> i) & 1 == 1;
            *along = if again {
                AGAIN
            } else {
                along.saturating_add(1)
            };
        }
        let changed = found.fits < CHANGED;
        if self.lost > 0 || !(changed || self.strange() != 0) {
            return;
        }
        let since = found.moved * self.moved.inverse();
        let before = self.outline_at(&self.moved);
        let Some(strayed) = crate::align::strayed(&self.last, &before, picture, &since) else {
            return;
        };
        for (i, along) in self.along.iter_mut().enumerate() {
            if ((strayed & !found.again) >> i) & 1 == 1 {
                *along = 0;
            }
        }
        let (all, strange) = (self.first.piece.cells(), self.strange());
        let whole = f64::from((all & !strange).count_ones()) / f64::from(all.count_ones().max(1));
        if !changed || whole <= COVERED {
            return;
        }
        let outline = self.outline_at(&found.moved);
        if let Some(piece) = Piece::new(picture, &outline, strange, self.freedom) {
            self.recent = Some(Anchor {
                piece,
                began: found.moved,
                off: found.off,
                whole,
            });
        }
    }
}

impl Anchor {
    /// Lays it over `picture`, from `expected` on: by its large copies alone where that fits.
    /// In the small ones what is broad is left, and light that slides would lead them away.
    fn look(&self, picture: &Picture, expected: DMat3) -> Option<Fit> {
        let near = self.settle(picture, expected);
        if near.is_some_and(|fit| alike(&fit, &[[0.8, 0.6]])) {
            return near;
        }
        let far = self.lay(picture, expected, false);
        let good = |fit: &Fit| fit.alike * fit.share;
        let both = near.into_iter().chain(far);
        both.max_by(|a, b| good(a).total_cmp(&good(b)))
    }

    /// The same from a place where it is all but right.
    fn settle(&self, picture: &Picture, there: DMat3) -> Option<Fit> {
        self.lay(picture, there, true)
    }

    /// Lays it over `picture`, from the likeliest place within `reach` of `expected` on.
    fn find(&self, picture: &Picture, expected: DMat3, reach: f64) -> Option<Fit> {
        let guess = expected * self.began.inverse();
        let there = self.piece.find(picture, guess, reach);
        self.lay(picture, there * self.began, false)
    }

    fn lay(&self, picture: &Picture, from: DMat3, close: bool) -> Option<Fit> {
        let guess = from * self.began.inverse();
        let mut fit = self.piece.align(picture, guess, close)?;
        fit.warp *= self.began;
        Some(fit)
    }
}

/// Whether it is as much alike, with as much of it in place, as one of `least` asks for.
fn alike(fit: &Fit, least: &[[f64; 2]]) -> bool {
    let enough = |[alike, share]: &[f64; 2]| fit.alike > *alike && fit.share > *share;
    least.iter().any(enough)
}

impl Analysis<'_> {
    /// The brightness of `image` around where `outline` is by `moved`, `reach` pixels
    /// farther; `None` where that is outside the picture.
    fn around(
        &self,
        image: &Image,
        outline: &[DVec2],
        moved: DMat3,
        reach: f64,
    ) -> Result<Option<Picture>, String> {
        let there: Vec<_> = outline.iter().map(|p| point(&moved, *p)).collect();
        let ((lo, hi), (from, to)) = (bounds(&there), bounds(outline));
        let factor = crate::align::pixel(to - from, growth(&moved, (from + to) * 0.5));
        let size = [image.texture().width(), image.texture().height()].map(|n| n / factor);
        let wide = f64::from(factor);
        let last = DVec2::new(f64::from(size[0]), f64::from(size[1]));
        let lo = ((lo - image.origin - reach) / wide).floor();
        let hi = ((hi - image.origin + reach) / wide).ceil();
        let (lo, hi) = (lo.clamp(DVec2::ZERO, last), hi.clamp(DVec2::ZERO, last));
        let [corner, size] = [lo, hi - lo].map(|v| v.as_uvec2());
        if size.min_element() < 2 {
            return Ok(None);
        }
        let area = Area {
            corner: (corner * factor).to_array(),
            size: size.to_array(),
            factor,
            field: image.field,
        };
        let light = (self.gpu.shrink).read(&self.gpu.gpu, image.texture(), area)?;
        let corner = image.origin + lo * wide;
        let size = size.to_array().map(|n| n as usize);
        Ok(Picture::new(corner, wide, size, light))
    }

    /// Follows `masks` (path at the start frame each) from the start frame in
    /// the analysis direction; `emit` gets every frame's paths, the start's
    /// first, and how sure they are. A frame it was not seen in comes again when
    /// it was found behind it.
    pub fn track_masks(
        &self,
        masks: &[(PrimPath, BezierPath)],
        method: MaskMethod,
        picture: &mut impl FnMut(Time) -> Result<Image, String>,
        mut emit: impl FnMut(Time, Vec<(PrimPath, BezierPath)>, f64) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut t = self.start;
        let shown = |t: Time| t >= self.lo && t < self.hi;
        if !shown(t) || !shown(t + self.stride) {
            return Err("No frame in this direction".into());
        }
        let image = picture(t)?;
        let mut followed = Vec::new();
        for (_, path) in masks {
            let around = self.around(&image, &outline(path), DMat3::IDENTITY, 8.0)?;
            let mask = around.and_then(|p| Followed::new(path, method.freedom(), p));
            followed.push(mask.ok_or("The mask is outside the picture")?);
        }
        drop(image);
        emit(t, masks.to_vec(), 100.)?;
        // The frames since all masks were last seen, and where they were taken to be.
        let mut unsure: Vec<(Time, Vec<Place>)> = Vec::new();
        let mut last: Vec<DMat3> = followed.iter().map(|m| m.moved).collect();
        let paths = |followed: &[Followed], places: &[DMat3]| {
            let of = masks.iter().zip(followed).zip(places);
            of.map(|(((name, _), mask), place)| (name.clone(), moved(&mask.path, place)))
                .collect::<Vec<_>>()
        };
        while !self.stop.load(Ordering::Relaxed) {
            let next = t + self.stride;
            if !shown(next) {
                break;
            }
            let image = picture(next)?;
            let mut places = Vec::new();
            for mask in &mut followed {
                let (expected, reach) = mask.expected();
                let around = self.around(&image, &mask.outline, expected, reach)?;
                places.push(mask.follow(around));
            }
            let sure = places.iter().map(|p| p.sure).fold(100.0, f64::min);
            let now: Vec<DMat3> = places.iter().map(|p| p.moved).collect();
            if sure > 0.0 {
                // Between where it was seen before and where it is now.
                let count = unsure.len() + 1;
                for (i, (time, places)) in unsure.drain(..).enumerate() {
                    let part = (i + 1) as f64 / count as f64;
                    let between =
                        |((place, from), to): ((&Place, &DMat3), &DMat3)| match place.sure > 0.0 {
                            true => place.moved,
                            false => *from * (1.0 - part) + *to * part,
                        };
                    let places: Vec<DMat3> =
                        places.iter().zip(&last).zip(&now).map(between).collect();
                    emit(time, paths(&followed, &places), 0.0)?;
                }
                last.clone_from(&now);
            } else {
                unsure.push((next, places));
            }
            emit(next, paths(&followed, &now), sure)?;
            t = next;
            if self.single {
                break;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
