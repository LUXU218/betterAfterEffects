//! Pure-Rust RIFX binary downgrader from AE 23.x `.aep` to legacy
//! AE 2022 (`22.x`), AE 2021 (`18.x`), and AE 2020 (`17.x`).
//!
//! Layout rules follow `docs/reference/ae/aep-versions.md` and direct chunk
//! inspections of AE 22.6 (`0x005d002b`) and AE 18.2 (`0x005d001b`) project
//! files:
//! - AE 22.x (`0x005d002b`, 22.6):
//!   - `ldta` records shrink from 164 to 160 bytes (pre-23 track matte uses the
//!     layer directly above; non-adjacent matte references are cleared and
//!     reported).
//!   - Removes the `LIST:tdbs` chunk introduced after `blsi` in AE 23.6.
//! - AE 2021 (`0x005d001b`, 18.2):
//!   - Everything in 22.x, plus removes AE 22.5+ JSON color chunks at root
//!     (`pcms`, `PwCs`, `pdvc` + their trailing `Utf8`) and inside `LIST:CLRS`
//!     (`mcsp`, `Mcsp`, `ocsp`, `hdrm`, `empd` + their trailing `Utf8`), and
//!     removes `fmpl` preview records.
//! - AE 2020 (`0x005d0012`, 17.7):
//!   - Everything in 21, plus removes AE 18.1+ `mrid` (root), `comr` (comp),
//!     `ADBE Layer Source Alternate` (`blsv`/`blsi`) property group, and clears
//!     the `0x04` marker header flag in `NmHd[3]`.

use anyhow::{Context, bail};

/// Legacy AE target older than AE 23.x.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LegacyTarget {
    /// After Effects 2020 (17.7)
    V20,
    /// After Effects 2021 (18.2)
    V21,
    /// After Effects 2022 (22.6)
    V22,
}

impl LegacyTarget {
    /// `(format, version)` header fields written into `head[0..8]` and `svap`.
    pub fn head(self) -> [u32; 2] {
        match self {
            // AE 22.6 (Windows): measured from AE 22.x Save a Copy output.
            LegacyTarget::V22 => [0x005d_002b, 0x0b33_063b],
            // AE 18.2 (Windows): measured from AE 2021 (18.2) project file.
            LegacyTarget::V21 => [0x005d_001b, 0x0b11_0625],
            // AE 17.7 (Windows): format in AE 17 range (between 16.0 0x005d0004
            // and 18.2 0x005d001b), version major=17 minor=7.
            LegacyTarget::V20 => [0x005d_0012, 0x0b0b_8600],
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            LegacyTarget::V22 => "AE 2022 (22.x)",
            LegacyTarget::V21 => "AE 2021 (18.x)",
            LegacyTarget::V20 => "AE 2020 (17.x)",
        }
    }
}

/// Warning emitted when a feature in the AE 23+ project cannot be kept verbatim
/// in the legacy target version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyLoss {
    pub place: String,
    pub message: String,
}

/// Downgrade an AE 23.x RIFX `.aep` byte buffer to `target` (22.x / 21 / 20),
/// and sanitize non-WAV audio importers (such as `.flac`) so Windows AE does
/// not abort opening the whole project with "File format not supported".
pub fn downgrade_from_v23(
    file: &[u8],
    target: LegacyTarget,
) -> anyhow::Result<(Vec<u8>, Vec<LegacyLoss>)> {
    rewrite_aep(file, Some(target))
}

/// Sanitize any `.aep` (including AE 26/25/24/23) so non-WAV audio assets
/// written with a `WAVE` importer fallback (like `.flac` / `.ogg` / `.opus`)
/// use the neutral `NI\0\0` importer instead of causing Windows After Effects
/// to reject the entire project on open.
pub fn sanitize_importers(file: &[u8]) -> anyhow::Result<Vec<u8>> {
    Ok(rewrite_aep(file, None)?.0)
}

fn rewrite_aep(
    file: &[u8],
    target: Option<LegacyTarget>,
) -> anyhow::Result<(Vec<u8>, Vec<LegacyLoss>)> {
    if file.len() < 12 || &file[0..4] != b"RIFX" || &file[8..12] != b"Egg!" {
        bail!("输入不是有效的 RIFX After Effects 工程数据");
    }
    let body_len = u32::from_be_bytes(file[4..8].try_into().unwrap()) as usize;
    let body_end = 8usize
        .checked_add(body_len)
        .filter(|&e| e <= file.len())
        .context("RIFX 头部长度无效")?;
    let body = &file[12..body_end];
    let trailing = &file[body_end..];

    let chunks = parse_chunks(body, 0)?;
    let mut ctx = Rewriter {
        target,
        comp_name: String::new(),
        losses: Vec::new(),
    };
    let mut out = Chunks(file[..12].to_vec());
    ctx.rewrite_root(&chunks, &mut out)?;

    let new_len = u32::try_from(out.0.len() - 8).context("重写后 RIFX 超过 4 GiB")?;
    out.0[4..8].copy_from_slice(&new_len.to_be_bytes());
    out.0.extend_from_slice(trailing);

    Ok((out.0, ctx.losses))
}

#[derive(Clone, Debug)]
struct Chunk<'a> {
    id: [u8; 4],
    list: Option<[u8; 4]>,
    data: &'a [u8],
    children: Vec<Chunk<'a>>,
}

impl<'a> Chunk<'a> {
    fn is(&self, id: &[u8; 4]) -> bool {
        &self.id == id
    }

    fn is_list(&self, ty: &[u8; 4]) -> bool {
        self.list.as_ref() == Some(ty)
    }

    fn child(&self, id: &[u8; 4]) -> Option<&Chunk<'a>> {
        self.children.iter().find(|c| c.is(id))
    }

    fn utf8(&self) -> Option<String> {
        self.child(b"Utf8")
            .map(|c| String::from_utf8_lossy(c.data).into_owned())
    }
}

const MAX_DEPTH: usize = 512;

fn parse_chunks(data: &[u8], depth: usize) -> anyhow::Result<Vec<Chunk<'_>>> {
    if depth > MAX_DEPTH {
        bail!("RIFX 块嵌套层数超限");
    }
    let mut out = Vec::new();
    let mut at = 0;
    while at + 8 <= data.len() {
        let id: [u8; 4] = data[at..at + 4].try_into().unwrap();
        let len = u32::from_be_bytes(data[at + 4..at + 8].try_into().unwrap()) as usize;
        let start = at + 8;
        let end = start
            .checked_add(len)
            .filter(|&e| e <= data.len())
            .with_context(|| format!("块 {:?} 长度越界", String::from_utf8_lossy(&id)))?;
        let payload = &data[start..end];
        if &id == b"LIST" && payload.len() >= 4 {
            let kind: [u8; 4] = payload[0..4].try_into().unwrap();
            let inside = &payload[4..];
            let children = if matches!(
                &kind,
                b"btdk" | b"EfdG" | b"Pefl" | b"gpuG" | b"CPPl" | b"ExEn" | b"LRdr" | b"sfnm"
            ) {
                Vec::new()
            } else {
                parse_chunks(inside, depth + 1)?
            };
            out.push(Chunk {
                id,
                list: Some(kind),
                data: inside,
                children,
            });
        } else {
            out.push(Chunk {
                id,
                list: None,
                data: payload,
                children: Vec::new(),
            });
        }
        at = end.checked_next_multiple_of(2).unwrap_or(data.len());
    }
    Ok(out)
}

#[derive(Default)]
struct Chunks(Vec<u8>);

impl Chunks {
    fn leaf(&mut self, tag: &[u8; 4], data: &[u8]) {
        self.0.extend_from_slice(tag);
        self.0.extend_from_slice(&(data.len() as u32).to_be_bytes());
        self.0.extend_from_slice(data);
        if !data.len().is_multiple_of(2) {
            self.0.push(0);
        }
    }

    fn list(&mut self, kind: &[u8; 4], body: Chunks) {
        self.0.extend_from_slice(b"LIST");
        self.0
            .extend_from_slice(&((body.0.len() + 4) as u32).to_be_bytes());
        self.0.extend_from_slice(kind);
        self.0.extend_from_slice(&body.0);
        if !body.0.len().is_multiple_of(2) {
            self.0.push(0);
        }
    }
}

struct Rewriter {
    target: Option<LegacyTarget>,
    comp_name: String,
    losses: Vec<LegacyLoss>,
}

impl Rewriter {
    fn is_legacy(&self) -> bool {
        self.target.is_some()
    }

    fn at_most(&self, t: LegacyTarget) -> bool {
        self.target.is_some_and(|cur| cur <= t)
    }

    fn record_loss(&mut self, place: impl Into<String>, message: impl Into<String>) {
        let one = LegacyLoss {
            place: place.into(),
            message: message.into(),
        };
        if !self.losses.contains(&one) {
            self.losses.push(one);
        }
    }

    fn rewrite_root(&mut self, chunks: &[Chunk<'_>], out: &mut Chunks) -> anyhow::Result<()> {
        let head_override = self.target.map(LegacyTarget::head);
        let drop_json_color = self.at_most(LegacyTarget::V21);
        let drop_v18_features = self.at_most(LegacyTarget::V20);

        let mut i = 0;
        while let Some(c) = chunks.get(i) {
            i += 1;
            if let Some([format, version]) = head_override {
                if c.is(b"head") {
                    if c.data.len() < 8 {
                        bail!("head 块长度不足");
                    }
                    let mut head = Vec::with_capacity(c.data.len());
                    head.extend_from_slice(&format.to_be_bytes());
                    head.extend_from_slice(&version.to_be_bytes());
                    head.extend_from_slice(&c.data[8..]);
                    out.leaf(b"head", &head);
                    continue;
                }
                if c.is(b"svap") {
                    out.leaf(b"svap", &version.to_be_bytes());
                    continue;
                }
            }
            if drop_v18_features && c.is(b"mrid") {
                continue;
            }
            if drop_json_color && (c.is(b"pcms") || c.is(b"PwCs") || c.is(b"pdvc")) {
                // Skip the paired trailing `Utf8` JSON payload.
                if chunks.get(i).is_some_and(|next| next.is(b"Utf8")) {
                    i += 1;
                }
                continue;
            }
            self.rewrite_chunk(c, out, None);
        }
        Ok(())
    }

    fn rewrite_chunk(&mut self, c: &Chunk<'_>, out: &mut Chunks, above_layer_id: Option<u32>) {
        match c.list.as_ref() {
            None => {
                if self.is_legacy() && c.is(b"ldta") {
                    out.leaf(b"ldta", &self.shrink_ldta(c.data, None, above_layer_id));
                } else if self.at_most(LegacyTarget::V21) && c.is(b"fmpl") {
                    // Introduced in AE 22.6/23.1; omit for AE 2021 and 2020.
                } else if self.at_most(LegacyTarget::V20) && c.is(b"comr") {
                    // Introduced in AE 18.1; omit for AE 2020.
                } else if self.at_most(LegacyTarget::V20) && c.is(b"NmHd") && c.data.len() > 3 {
                    let mut head = c.data.to_vec();
                    head[3] &= !0x04;
                    out.leaf(b"NmHd", &head);
                } else {
                    out.leaf(&c.id, c.data);
                }
            }
            Some(kind)
                if matches!(
                    kind,
                    b"btdk" | b"EfdG" | b"Pefl" | b"gpuG" | b"CPPl" | b"ExEn" | b"LRdr" | b"sfnm"
                ) =>
            {
                // Preserve verbatim without re-parsing internal layouts.
                out.list(kind, Chunks(c.data.to_vec()));
            }
            Some(b"Pin ") => {
                let mut inside = Chunks::default();
                self.rewrite_pin(&c.children, &mut inside);
                out.list(b"Pin ", inside);
            }
            Some(b"Item") => {
                let prev = std::mem::replace(&mut self.comp_name, c.utf8().unwrap_or_default());
                let mut inside = Chunks::default();
                self.rewrite_children(&c.children, &mut inside);
                self.comp_name = prev;
                out.list(b"Item", inside);
            }
            Some(b"Layr") => {
                let mut inside = Chunks::default();
                let layer_name = c.utf8().unwrap_or_default();
                for child in &c.children {
                    if self.is_legacy() && child.is(b"ldta") {
                        let shrunk =
                            self.shrink_ldta(child.data, Some(&layer_name), above_layer_id);
                        inside.leaf(b"ldta", &shrunk);
                    } else {
                        self.rewrite_chunk(child, &mut inside, None);
                    }
                }
                out.list(b"Layr", inside);
            }
            Some(b"tdgp") => {
                let mut inside = Chunks::default();
                self.rewrite_tdgp(&c.children, &mut inside);
                out.list(b"tdgp", inside);
            }
            Some(b"CLRS") if self.at_most(LegacyTarget::V21) => {
                let mut inside = Chunks::default();
                self.rewrite_legacy_clrs(&c.children, &mut inside);
                out.list(b"CLRS", inside);
            }
            Some(kind) => {
                let mut inside = Chunks::default();
                self.rewrite_children(&c.children, &mut inside);
                out.list(kind, inside);
            }
        }
    }

    /// Rewrite a footage `Pin ` list: when BAE fell back to the `WAVE` importer
    /// for a non-WAV audio file (such as `.flac` / `.ogg` / `.opus`), switch it
    /// to the neutral `NI\0\0` importer so Windows AE opens the project cleanly
    /// instead of aborting with "File format not supported".
    fn rewrite_pin(&mut self, children: &[Chunk<'_>], out: &mut Chunks) {
        let needs_ni_audio = pin_is_non_wav_with_wave_codec(children);
        for child in children {
            if needs_ni_audio && child.is(b"sspc") && child.data.len() >= 26 {
                let mut sspc = child.data.to_vec();
                sspc[22..26].copy_from_slice(b"NI\0\0");
                out.leaf(b"sspc", &sspc);
            } else if needs_ni_audio && child.is(b"opti") {
                out.leaf(b"opti", &ni_audio_opti());
            } else {
                self.rewrite_chunk(child, out, None);
            }
        }
    }

    fn rewrite_children(&mut self, children: &[Chunk<'_>], out: &mut Chunks) {
        let mut above_layer_id: Option<u32> = None;
        let mut i = 0;
        while let Some(c) = children.get(i) {
            i += 1;
            if c.is_list(b"Layr") {
                let this_id = c.child(b"ldta").and_then(|d| u32_be(d.data, 0));
                self.rewrite_chunk(c, out, above_layer_id);
                above_layer_id = this_id;
                continue;
            }
            if self.is_legacy() && c.is(b"blsi") {
                self.rewrite_chunk(c, out, None);
                // AE 23.6 added a `LIST:tdbs` right after `blsi`; remove it for <= 22.x.
                if children.get(i).is_some_and(|next| next.is_list(b"tdbs")) {
                    i += 1;
                }
                continue;
            }
            self.rewrite_chunk(c, out, None);
        }
    }

    fn rewrite_tdgp(&mut self, children: &[Chunk<'_>], out: &mut Chunks) {
        let drop_source_alternate = self.at_most(LegacyTarget::V20);
        let mut i = 0;
        while let Some(c) = children.get(i) {
            i += 1;
            if drop_source_alternate && c.is(b"tdmn") {
                let name = cstr(c.data);
                if name == "ADBE Layer Source Alternate" {
                    // Drop the entire AE 18.1+ source alternate group until next `tdmn`.
                    while children.get(i).is_some_and(|next| !next.is(b"tdmn")) {
                        i += 1;
                    }
                    continue;
                }
            }
            if self.is_legacy() && c.is(b"blsi") {
                self.rewrite_chunk(c, out, None);
                if children.get(i).is_some_and(|next| next.is_list(b"tdbs")) {
                    i += 1;
                }
                continue;
            }
            self.rewrite_chunk(c, out, None);
        }
    }

    /// Strip AE 22.5+ JSON color chunks from `LIST:CLRS` for AE 2021 / 2020.
    fn rewrite_legacy_clrs(&self, children: &[Chunk<'_>], out: &mut Chunks) {
        let mut i = 0;
        while let Some(c) = children.get(i) {
            i += 1;
            if c.is(b"mcsp") || c.is(b"Mcsp") || c.is(b"ocsp") || c.is(b"hdrm") || c.is(b"empd") {
                if children.get(i).is_some_and(|next| next.is(b"Utf8")) {
                    i += 1;
                }
                continue;
            }
            out.leaf(&c.id, c.data);
        }
    }

    /// Shrink a 164-byte AE 23+ `ldta` record back to 160 bytes for AE <= 22.x.
    fn shrink_ldta(
        &mut self,
        data: &[u8],
        layer_name: Option<&str>,
        above_layer_id: Option<u32>,
    ) -> Vec<u8> {
        if data.len() <= 160 {
            return data.to_vec();
        }
        let mut out = data[..160].to_vec();
        let matte_type = out.get(107).copied().unwrap_or(0);
        if matte_type != 0 && data.len() >= 164 {
            let matte_layer = u32_be(data, 160).unwrap_or(0);
            if matte_layer != 0 && Some(matte_layer) != above_layer_id {
                // Non-adjacent track matte (AE 23+ feature): pre-23 AE can only
                // matte from the layer directly above, so clear to avoid using
                // an unrelated layer as matte.
                out[107] = 0;
                let place = match layer_name.filter(|s| !s.is_empty()) {
                    Some(l) if !self.comp_name.is_empty() => format!("{} › {l}", self.comp_name),
                    Some(l) => l.to_owned(),
                    None => self.comp_name.clone(),
                };
                let target_label = self.target.map(LegacyTarget::label_zh).unwrap_or("AE 2022");
                self.record_loss(
                    place,
                    format!(
                        "使用了 AE 23+ 跨层轨道遮罩，{target_label} 仅支持相邻上一层作为遮罩，已清除该层遮罩设置",
                    ),
                );
            }
        }
        out
    }
}

fn pin_is_non_wav_with_wave_codec(children: &[Chunk<'_>]) -> bool {
    let is_wave = children
        .iter()
        .find(|c| c.is(b"sspc"))
        .and_then(|c| c.data.get(22..26))
        == Some(b"WAVE");
    if !is_wave {
        return false;
    }
    let Some(als2) = children.iter().find(|c| c.is_list(b"Als2")) else {
        return false;
    };
    let Some(alas) = als2.child(b"alas") else {
        return false;
    };
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(alas.data) else {
        return false;
    };
    let Some(fullpath) = val.get("fullpath").and_then(|v| v.as_str()) else {
        return false;
    };
    let ext = std::path::Path::new(fullpath)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    matches!(
        ext.as_deref(),
        Some("flac" | "ogg" | "opus" | "oga" | "wma" | "alac" | "webm")
    )
}

/// Neutral 90-byte `NI\0\0` (`INFL`) audio importer options record.
fn ni_audio_opti() -> [u8; 90] {
    let mut opt = [0u8; 90];
    opt[0..4].copy_from_slice(b"NI\0\0");
    opt[4..6].copy_from_slice(&5u16.to_be_bytes());
    opt[6..10].copy_from_slice(&90u32.to_be_bytes());
    opt[30..34].copy_from_slice(b"INFL");
    opt[34..38].copy_from_slice(&[0xFF; 4]);
    opt[46] = 1;
    opt[58] = 1;
    opt
}

fn u32_be(data: &[u8], offset: usize) -> Option<u32> {
    let slice: [u8; 4] = data.get(offset..offset + 4)?.try_into().ok()?;
    Some(u32::from_be_bytes(slice))
}

fn cstr(data: &[u8]) -> String {
    let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
    String::from_utf8_lossy(&data[..end]).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_ldta_164(layer_id: u32, matte_type: u8, matte_layer_id: u32) -> Vec<u8> {
        let mut d = vec![0u8; 164];
        d[0..4].copy_from_slice(&layer_id.to_be_bytes());
        d[107] = matte_type;
        d[160..164].copy_from_slice(&matte_layer_id.to_be_bytes());
        d
    }

    fn make_v23_fixture() -> Vec<u8> {
        let mut root = Chunks::default();
        root.leaf(b"svap", &0x0b3b_063eu32.to_be_bytes());
        let mut head = vec![0u8; 20];
        head[0..4].copy_from_slice(&0x005e_0009u32.to_be_bytes());
        head[4..8].copy_from_slice(&0x0b3b_063eu32.to_be_bytes());
        root.leaf(b"head", &head);
        root.leaf(b"mrid", &[0; 4]);
        root.leaf(b"pcms", &[1]);
        root.leaf(b"Utf8", b"{}");
        root.leaf(b"PwCs", &[1]);
        root.leaf(b"Utf8", b"{}");
        root.leaf(b"pdvc", &[1]);
        root.leaf(b"Utf8", b"{}");

        let mut comp = Chunks::default();
        comp.leaf(b"Utf8", b"Main");
        comp.leaf(b"comr", &[0]);
        // Layer 1 (id 10): matte source
        let mut l1 = Chunks::default();
        l1.leaf(b"ldta", &make_ldta_164(10, 0, 0));
        l1.leaf(b"Utf8", b"MatteA");
        comp.list(b"Layr", l1);
        // Layer 2 (id 11): adjacent alpha matte referencing Layer 1 (id 10) -> kept
        let mut l2 = Chunks::default();
        l2.leaf(b"ldta", &make_ldta_164(11, 1, 10));
        l2.leaf(b"Utf8", b"AdjacentFill");
        comp.list(b"Layr", l2);
        // Layer 3 (id 12): non-adjacent alpha matte referencing Layer 1 (id 10) -> cleared + reported
        let mut l3 = Chunks::default();
        l3.leaf(b"ldta", &make_ldta_164(12, 1, 10));
        l3.leaf(b"Utf8", b"RemoteFill");
        comp.list(b"Layr", l3);

        let mut fold = Chunks::default();
        fold.list(b"Item", comp);
        root.list(b"Fold", fold);

        let mut file = Vec::new();
        file.extend_from_slice(b"RIFX");
        file.extend_from_slice(&((root.0.len() + 4) as u32).to_be_bytes());
        file.extend_from_slice(b"Egg!");
        file.extend_from_slice(&root.0);
        file
    }

    #[test]
    fn adjacent_matte_kept_and_non_adjacent_matte_cleared_with_loss() {
        let v23 = make_v23_fixture();
        let (v22, losses) = downgrade_from_v23(&v23, LegacyTarget::V22).unwrap();
        assert_eq!(losses.len(), 1);
        assert_eq!(losses[0].place, "Main › RemoteFill");

        let body_len = u32::from_be_bytes(v22[4..8].try_into().unwrap()) as usize;
        let chunks = parse_chunks(&v22[12..8 + body_len], 0).unwrap();
        let fold = chunks.iter().find(|c| c.is_list(b"Fold")).unwrap();
        let item = fold.children.iter().find(|c| c.is_list(b"Item")).unwrap();
        let layers: Vec<&Chunk<'_>> = item
            .children
            .iter()
            .filter(|c| c.is_list(b"Layr"))
            .collect();
        assert_eq!(layers.len(), 3);
        for l in &layers {
            assert_eq!(l.child(b"ldta").unwrap().data.len(), 160);
        }
        assert_eq!(layers[1].child(b"ldta").unwrap().data[107], 1);
        assert_eq!(layers[2].child(b"ldta").unwrap().data[107], 0);
    }

    #[test]
    fn v21_and_v20_strip_expected_chunks() {
        let v23 = make_v23_fixture();
        let (v21, _) = downgrade_from_v23(&v23, LegacyTarget::V21).unwrap();
        let len21 = u32::from_be_bytes(v21[4..8].try_into().unwrap()) as usize;
        let c21 = parse_chunks(&v21[12..8 + len21], 0).unwrap();
        assert!(c21.iter().any(|c| c.is(b"mrid")));
        assert!(
            !c21.iter()
                .any(|c| c.is(b"pcms") || c.is(b"PwCs") || c.is(b"pdvc"))
        );

        let (v20, _) = downgrade_from_v23(&v23, LegacyTarget::V20).unwrap();
        let len20 = u32::from_be_bytes(v20[4..8].try_into().unwrap()) as usize;
        let c20 = parse_chunks(&v20[12..8 + len20], 0).unwrap();
        assert!(!c20.iter().any(|c| c.is(b"mrid")));
        let fold = c20.iter().find(|c| c.is_list(b"Fold")).unwrap();
        let item = fold.children.iter().find(|c| c.is_list(b"Item")).unwrap();
        assert!(!item.children.iter().any(|c| c.is(b"comr")));
    }
}
