//! Track Mask (AE: Animation ▸ Track Mask, the Tracker panel's Method and
//! Track Selected Masks): the image inside each selected mask is laid over every
//! other frame by the transform the chosen method allows, and the mask path moves
//! with it. It is compared with the frame the mask was made on, not with the one
//! before: what each step is off by would add up, and what was hidden for a while
//! would be gone for good.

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
    /// From where the mask began to where it was in this picture.
    began: DMat3,
}

/// A mask underway.
struct Followed {
    path: BezierPath,
    outline: Vec<DVec2>,
    freedom: Freedom,
    first: Anchor,
    /// It as it was last recognized for sure; at first the first.
    recent: Option<Anchor>,
    /// The picture it was last seen in.
    last: Picture,
    /// The share of its tiles that fits what it was recently, on average.
    usual: f64,
    /// Frames in a row in which only that was recognized, and moved on as one.
    calm: u32,
    /// From where it began to where it is.
    moved: DMat3,
    /// How far its middle goes in a frame, and went in the last ones.
    velocity: DVec2,
    way: VecDeque<DVec2>,
    /// Frames since it was last seen.
    lost: u32,
}

/// Where a mask is in a frame.
struct Place {
    moved: DMat3,
    /// How alike it is to how it began, 0 to 100; 0: it is not seen, and goes on as it
    /// went.
    sure: f64,
}

/// Less alike than this, or with fewer of its tiles in place, a mask is not recognized;
/// with fewer still where those are more alike.
const KNOWN: [[f64; 2]; 2] = [[0.75, 0.35], [0.82, 0.25]];
/// The same where it is far from where it should be: a plain place looks like many others.
const JUMPED: [[f64; 2]; 1] = [[0.88, 0.6]];
/// The same for what it was recently.
const RECENT: [[f64; 2]; 1] = [[0.85, 0.45]];
/// The same for what it was a frame ago, where it changes slowly, and fast.
const CALMLY: [[f64; 2]; 1] = [[0.9, 0.7]];
const STEP: [[f64; 2]; 1] = [[0.93, 0.8]];
/// The same for some of it still being as it began: what covers all of it is not the mask.
const SOME: [[f64; 2]; 3] = [[0.6, 0.15], KNOWN[0], KNOWN[1]];
/// With fewer of its tiles in place, how it began does not tell better than how it was
/// recently where it is.
const CORRECTS: f64 = 0.5;
/// With fewer of its tiles in place, something may be in front of it.
const CLEAR: f64 = 0.7;
/// After so many calm frames it has changed.
const CALM: u32 = 3;
/// How far off a mask is looked for at most, in pixels, when it was not seen for long.
const FAR: f64 = 200.0;

impl Followed {
    fn new(path: &BezierPath, freedom: Freedom, picture: Picture) -> Option<Self> {
        let outline = outline(path);
        let first = Anchor {
            piece: Piece::new(&picture, &outline, 0, freedom)?,
            began: DMat3::IDENTITY,
        };
        Some(Self {
            path: path.clone(),
            outline,
            freedom,
            first,
            recent: None,
            last: picture,
            usual: 1.0,
            calm: 0,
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

    /// What to compare it with from now on: it as `picture` shows it by `moved`, but for
    /// what is `without`.
    fn anchor(&self, picture: &Picture, moved: DMat3, without: Cells) -> Option<Anchor> {
        Some(Anchor {
            piece: Piece::new(picture, &self.outline_at(&moved), without, self.freedom)?,
            began: moved,
        })
    }

    /// What moved with it since the frame before, by which it is at `moved` in `picture`;
    /// what did not is no part of it.
    fn with_it(&self, picture: &Picture, moved: DMat3) -> Option<Cells> {
        let before = self.anchor(&self.last, self.moved, 0)?;
        let fit = before.look(picture, moved, None)?;
        fit.unfit.filter(|_| fit.alike > RECENT[0][0])
    }

    /// Follows it to `picture`. First comes where it is by what it was recently: from one
    /// frame to the next it does not slip. How it began then puts that right, a little at a
    /// time; where that says something quite different, it is wrong.
    fn go_on(&mut self, picture: &Picture, expected: DMat3) -> Option<(Fit, f64)> {
        let long = self.long(&expected);
        let (slack, near) = (0.01 * long + 1.0, 0.12 * long + 6.0);
        let by_first = |from| self.first.look(picture, from, None);
        let recent = match &self.recent {
            Some(recent) => recent.look(picture, expected, None),
            None => by_first(expected),
        };
        let is_near = |fit: &Fit, by: f64| self.apart(&fit.warp, &expected) < by;
        let good = recent.filter(|fit| alike(fit, &RECENT) && is_near(fit, near));
        let first = match (&self.recent, good) {
            (None, _) => recent,
            (_, Some(good)) => by_first(good.warp),
            _ => by_first(expected),
        };
        let known = first.filter(|fit| alike(fit, &KNOWN) && is_near(fit, near));
        let right = known.filter(|first| match &good {
            Some(good) => first.share > CORRECTS && self.apart(&first.warp, &good.warp) < slack,
            None => is_near(first, 0.03 * long + 3.0),
        });
        if let Some(fit) = right {
            // What is in front of it does not become a part of it.
            let without = match fit.share >= CLEAR {
                true => fit.unfit,
                false => self.with_it(picture, fit.warp),
            };
            self.renew(picture, fit.warp, without);
            return Some((fit, sure(&fit)));
        }
        // How much of it is as it began, where it is said to be: no more than doubtful.
        let doubtful = |first: Option<Fit>, fit: &Fit| {
            let there = first.filter(|first| self.apart(&first.warp, &fit.warp) < 3.0 * slack);
            there.map_or(1.0, |first| sure(&first).clamp(1.0, 79.0))
        };
        if let Some(fit) = good {
            let doubtful = doubtful(first, &fit);
            // Its first picture is no help any more. Where it goes on as one, and about as
            // much of it fits from frame to frame, it has changed; else something comes in
            // front of it.
            let before = self.anchor(&self.last, self.moved, 0);
            let since = before.and_then(|before| before.look(picture, fit.warp, None));
            let same = since.is_some_and(|since| {
                alike(&since, &CALMLY)
                    && self.apart(&since.warp, &fit.warp) < slack
                    && fit.share > self.usual - 0.15
            });
            self.calm = if same { self.calm + 1 } else { 0 };
            self.usual += 0.25 * (fit.share - self.usual);
            if self.calm >= CALM && fit.share < 0.85 {
                self.renew(picture, fit.warp, since.and_then(|since| since.unfit));
            }
            return Some((fit, doubtful));
        }
        // It changes fast, but goes on where it should.
        let before = self.anchor(&self.last, self.moved, 0)?;
        let step = before.look(picture, expected, None)?;
        if !alike(&step, &STEP) || !is_near(&step, 0.015 * long + 1.5) {
            return None;
        }
        let first = by_first(step.warp).filter(|first| {
            alike(first, &SOME) && self.apart(&first.warp, &step.warp) < 3.0 * slack
        })?;
        let doubtful = doubtful(Some(first), &step);
        self.renew(picture, step.warp, step.unfit);
        Some((step, doubtful))
    }

    /// It is compared with what it looks like in `picture` from now on, without the parts
    /// that are something else.
    fn renew(&mut self, picture: &Picture, moved: DMat3, without: Option<Cells>) {
        self.calm = 0;
        if let Some(anchor) = without.and_then(|w| self.anchor(picture, moved, w)) {
            self.recent = Some(anchor);
            self.usual = 1.0;
        }
    }

    /// Looks for it where it jumped, or comes back from behind something.
    fn find(&mut self, picture: &Picture, expected: DMat3, reach: f64) -> Option<Fit> {
        let lost = f64::from(self.lost);
        let near = 0.03 * self.long(&expected) + 3.0 + 3.0 * lost;
        let most = 1.0 / (0.85 - 0.02 * lost.min(20.0));
        let is_it = |fit: &Fit| {
            let grown = growth(&fit.warp, self.middle()) / growth(&self.moved, self.middle());
            let close = self.apart(&fit.warp, &expected) < near;
            (alike(fit, &JUMPED) || (close && alike(fit, &KNOWN)))
                && (1.0 / most..most).contains(&grown)
        };
        let good = |fit: &Fit| fit.alike * fit.share;
        let first = self.first.look(picture, expected, Some(reach));
        let first = first.filter(is_it);
        if let Some(fit) = first
            && good(&fit) > 0.6
        {
            self.renew(picture, fit.warp, fit.unfit);
            return Some(fit);
        }
        let recent = self.recent.as_ref();
        let recent = recent.and_then(|recent| recent.look(picture, expected, Some(reach)));
        let found = first.into_iter().chain(recent.filter(is_it));
        found.max_by(|a, b| good(a).total_cmp(&good(b)))
    }

    /// Where it is in the next frame, by what `picture` shows around where it should be.
    fn follow(&mut self, picture: Option<Picture>) -> Place {
        let (expected, reach) = self.expected();
        let seen = picture.and_then(|picture| {
            let on = match self.lost {
                0 => self.go_on(&picture, expected),
                _ => None,
            };
            let found = on.or_else(|| {
                let fit = self.find(&picture, expected, reach)?;
                Some((fit, sure(&fit)))
            });
            found.map(|(fit, sure)| (fit, sure, picture))
        });
        let Some((fit, sure, picture)) = seen else {
            self.moved = expected;
            self.calm = 0;
            self.lost += 1;
            return Place {
                moved: expected,
                sure: 0.0,
            };
        };
        let middle = self.middle();
        let way = point(&fit.warp, middle) - point(&self.moved, middle);
        let faster = way / f64::from(1 + self.lost) - self.velocity;
        // One jump does not make it fast.
        self.velocity += faster.clamp_length_max(0.04 * self.long(&fit.warp) + 2.0);
        self.way.push_back(self.velocity);
        if self.way.len() > 8 {
            self.way.pop_front();
        }
        self.moved = fit.warp;
        self.lost = 0;
        self.last = picture;
        Place {
            moved: fit.warp,
            sure,
        }
    }
}

impl Anchor {
    /// Lays it over `picture`, from `expected` on or, with `reach`, from the likeliest
    /// place within it.
    fn look(&self, picture: &Picture, expected: DMat3, reach: Option<f64>) -> Option<Fit> {
        let mut guess = expected * self.began.inverse();
        if let Some(reach) = reach {
            guess = self.piece.find(picture, guess, reach);
        }
        let mut fit = self.piece.align(picture, guess)?;
        fit.warp *= self.began;
        Some(fit)
    }
}

/// How sure `fit` is, from 0 to 100.
fn sure(fit: &Fit) -> f64 {
    100.0 * fit.alike.clamp(0.0, 1.0) * (fit.share / CLEAR).min(1.0)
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
