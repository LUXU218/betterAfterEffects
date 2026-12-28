//! Layers that show and that an effect of another layer reads in the same frame. Who reads
//! one gets all of it, with what its effects draw around it; what shows is a part of that at
//! most. The two were different pictures of the same effects, which drew twice. Now the layer
//! is shown from the picture that is read.
//!
//! Nothing is kept for this: in a frame both read one node, and from frame to frame the layer
//! cache finds it by its key, as every other.

use super::cover::shows;
use super::*;

/// How many times what a comp shows of a layer all of the layer may be, for it to be shown
/// from the picture of all of it. That one is drawn in any case, for who reads it, so that
/// showing it never draws more; but it takes its memory until the comp is put together, where
/// before only what shows did. 4: a pre-comp of 8K in a comp of 4K, the most that is usual,
/// 253 MiB in place of 63 (16-bit floats). Chosen by that sum, not measured yet (#2758).
const WHOLE_TIMES: u64 = 4;

/// Which layers of a comp are read by effects of its other layers at the comp's own time.
pub(super) struct Readers {
    /// The comp: it stays where it is while its layers are planned.
    comp: *const RenderComp,
    read: Vec<Read>,
}

struct Read {
    layer: usize,
    by: usize,
    /// With its masks and effects; without the effects.
    effects: bool,
}

impl Default for Readers {
    fn default() -> Self {
        Self {
            comp: std::ptr::null(),
            read: Vec::new(),
        }
    }
}

/// How the picture a layer shows would be to all of the one that is read of it.
pub(super) struct Shown {
    /// All of its own pixels, and those of them the comp shows.
    pub own: IRect,
    pub seen: IRect,
    /// All that its effects draw.
    pub all: IRect,
    /// Each effect would draw all it can, of all it can get: the same picture, if that is
    /// what covers [`Self::all`].
    pub same: bool,
    /// Its texels are texels of the comp.
    pub on_texels: bool,
    /// Where they are not, it may be read between them from a larger picture, too.
    pub between: bool,
    /// Its content is one colour, or all of it is needed for what shows.
    pub same_content: bool,
}

impl Builder<'_, '_> {
    /// Who reads whom in `comp`, of which `region` is drawn, as far as those who read are
    /// drawn themselves: they show, are the matte of one that does, or are read with their
    /// effects. `hidden`: the layers nothing shows of ([`cover::Cover::hidden`]).
    #[inline(never)]
    pub(super) fn readers(
        &mut self,
        comp: &RenderComp,
        hidden: &[bool],
        region: IRect,
        scale: f64,
    ) -> Readers {
        let mut read = Vec::new();
        let layers = &comp.layers;
        let set = |(_, v): &(u32, Value)| matches!(v, Value::PrimRef(_));
        let reads_some = |l: &RenderLayer| {
            let mut effects = l.effects.iter().filter(|e| e.enabled);
            effects.any(|e| e.params.iter().any(set))
        };
        // (Nearly no comp has one, and nothing more is done for it.)
        let mut next: Vec<(usize, bool)> = Vec::new();
        if !self.whole_layers && crate::testing::shown_as_read() && layers.iter().any(reads_some) {
            let drawn = |i: &usize| shows(&layers[*i]) && !hidden[*i];
            next.extend((0..layers.len()).filter(drawn).map(|i| (i, true)));
        }
        let mut done = vec![false; if next.is_empty() { 0 } else { layers.len() }];
        while let Some((by, placed)) = next.pop() {
            let Some(layer) = layers.get(by).filter(|l| !done[by] && l.active) else {
                continue;
            };
            if placed && (layer.opacity <= 0.0 || self.misses(layer, region, scale)) {
                continue;
            }
            done[by] = true;
            next.extend(layer.track_matte.iter().map(|m| (m.layer, true)));
            for effect in layer.effects.iter().filter(|e| e.enabled) {
                let Some(draws) = self.effects.get(&effect.effect) else {
                    continue;
                };
                for (id, value) in effect.params.iter().filter(|p| set(p)) {
                    let Value::PrimRef(path) = value else {
                        continue;
                    };
                    let own = |(l, _): &(PrimPath, _)| l == path;
                    let Some(at) = layers.iter().position(|l| l.path == *path) else {
                        continue;
                    };
                    // (A pre-comp whose Essential Properties it sees with values of its own
                    // is another picture.)
                    if at == by || layer.read_precomps.iter().any(own) || !draws.renders_pixels() {
                        continue;
                    }
                    let stage = effect.param(layer_stage_id(*id)).and_then(Value::as_f64);
                    // (An adjustment layer is read without its effects, and so are two layers
                    // that read each other: [`Builder::layer_input`].)
                    let effects = stage == Some(3.0)
                        && !layers[at].adjustment
                        && !reads(layers, path, &layer.path);
                    if effects {
                        next.push((at, false));
                    }
                    // (Some get no more of a source than they need.)
                    let part =
                        matches!(stage, None | Some(1.0)) && draws.accepts_aligned_layer_roi();
                    if !part {
                        read.push(Read {
                            layer: at,
                            by,
                            effects,
                        });
                    }
                }
            }
        }
        Readers { comp, read }
    }

    /// Whether nothing of `layer` is in `region`, as far as is known before it is planned.
    /// (Not of what its effects draw around it: then a layer it reads is drawn twice.)
    fn misses(&mut self, layer: &RenderLayer, region: IRect, scale: f64) -> bool {
        if layer.adjustment || layer.effects.is_empty() || comp_space_effects(layer) {
            return false;
        }
        let bare = RenderLayer {
            effects: Vec::new(),
            ..layer.clone()
        };
        let extent = (self.placed(&bare, scale)).and_then(|placed| placed.extent(&bare));
        extent.is_some_and(|extent| extent.intersect(&region).is_empty())
    }

    /// Whether layer `index` of `comp`, planned for `pass`, shows and is read by an effect of
    /// another layer.
    pub(super) fn is_read(&self, comp: &RenderComp, index: usize, pass: LayerPass) -> bool {
        matches!(pass, LayerPass::Composite | LayerPass::BeforeStyles)
            && (self.readers.read.iter().any(|r| r.layer == index))
            && std::ptr::eq(self.readers.comp, comp)
    }

    /// Who reads layer `index` of `comp`, with its effects or not.
    fn read_by(&self, comp: &RenderComp, index: usize, effects: bool) -> Option<usize> {
        if !std::ptr::eq(self.readers.comp, comp) || comp.layers[index].adjustment {
            return None;
        }
        let mut read = self.readers.read.iter();
        (read.find(|r| r.layer == index && r.effects == effects)).map(|r| r.by)
    }

    /// The picture that an effect of another layer reads of layer `index` of `comp` with its
    /// masks and effects, if the layer may be shown from it. `effects`: the layer's.
    #[inline(never)]
    pub(super) fn as_it_is_read(
        &mut self,
        comp: &RenderComp,
        index: usize,
        effects: &[(Arc<dyn Effect>, RenderEffect)],
        shown: &Shown,
        scale: f64,
        depth: usize,
    ) -> Result<Option<NodeId>, RenderError> {
        let Some(by) = self.read_by(comp, index, true) else {
            return Ok(None);
        };
        let layer = &comp.layers[index];
        // (What one of its effects gets in a frame that comes next is planned.)
        let until = |(until, _): &(PrimPath, _)| layer.effects.iter().any(|e| e.path == *until);
        let parts = in_parts(effects);
        let fits = self.fits(shown, true, parts);
        // (One of those whose parts are only as good as the same has a way of its own to draw
        // an opaque picture, Drop Shadow, and only a layer that shows is told to be one.)
        let export = self.purpose == crate::RenderPurpose::Final;
        let same = shown.same && (!export || parts != Some(false));
        if self.until.as_ref().is_some_and(until)
            || self.resolving.contains(&layer.path)
            || !fits && !same
        {
            return Ok(None);
        }
        let read = LayerDependency {
            layer: layer.path.clone(),
            time: comp.time,
            stage: LayerStage::EffectsAndMasks,
        };
        let by = Some(&comp.layers[by].path);
        let Some((node, _)) = self.layer_input(comp, &read, by, None, scale, depth)? else {
            return Ok(None);
        };
        let rect = self.nodes[node.index()].rect;
        let there = same && rect == shown.all || fits && rect.contains(&shown.all);
        Ok((there && self.keeps_whole(rect, shown)).then_some(node))
    }

    /// Whether all of the comp in layer `index` of `comp` is to be drawn for what shows of the
    /// layer: an effect of another layer reads all of it. `effects`: the layer's.
    #[inline(never)]
    pub(super) fn is_read_whole(
        &self,
        comp: &RenderComp,
        index: usize,
        effects: &[(Arc<dyn Effect>, RenderEffect)],
        shown: &Shown,
    ) -> bool {
        self.read_by(comp, index, false).is_some()
            && self.fits(shown, false, in_parts(effects))
            && self.keeps_whole(shown.own, shown)
    }

    /// Whether what shows is the same from the picture of all of a layer. In an export to the
    /// last bit; in a preview, where the layer is moved or scaled and so read between its
    /// texels, but for half a level of 8 bits. That goes by the comp and the request alone: a
    /// frame looks the same while it plays and when it stands. `with`: its effects, which draw
    /// a part as `parts` says ([`in_parts`]).
    fn fits(&self, shown: &Shown, with: bool, parts: Option<bool>) -> bool {
        match self.purpose {
            crate::RenderPurpose::Final => {
                with && parts == Some(true) && shown.on_texels && shown.same_content && self.clamp
            }
            crate::RenderPurpose::Preview => parts.is_some() && (shown.on_texels || shown.between),
        }
    }

    /// Whether a picture that covers `whole` may wait until its comp is put together.
    fn keeps_whole(&self, whole: IRect, shown: &Shown) -> bool {
        let texel = if self.float_output { 16 } else { 8 };
        shown.own.area() <= WHOLE_TIMES * shown.own.intersect(&shown.seen).area()
            && whole.area() * texel <= self.sources.room_for_whole()
    }
}
