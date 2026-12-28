use super::*;
use crate::actions::ids;

/// Undo until the comp is what it was: how often, and how long each way takes.
fn once(h: &mut H, tl: &mut TimelinePanel, inv: &Invocation) -> (usize, f64, f64) {
    let text = |h: &H| bae_model::export_flattened_json(&h.stage).to_string();
    let before = text(h);
    h.stage.clear_undo();
    let t = std::time::Instant::now();
    let r = h.action(tl, inv.clone());
    h.apply_unchecked(&r);
    let doing = t.elapsed().as_secs_f64() * 1e3;
    assert_ne!(before, text(h), "{} changed nothing", inv.id);
    let (mut times, mut undoing) = (0, 0.0);
    let t = std::time::Instant::now();
    while h.stage.undo(&h.author).is_some() {
        times += 1;
    }
    undoing += t.elapsed().as_secs_f64() * 1e3;
    assert_eq!(before, text(h), "{} is not undone", inv.id);
    (times, doing, undoing)
}

impl H {
    fn apply_unchecked(&mut self, r: &PanelRequests) {
        for inv in r.invocations.iter().filter(|i| !i.id.starts_with("ui.")) {
            if let Err(e) = self.reg.execute(&mut self.stage, &self.author, &inv.id, inv.params.clone()) { eprintln!("{}: {e}", inv.id); }
        }
    }
}

#[test]
fn one_undo_before_and_after() {
    let ops = [
        ("Alt+Shift+P", ids::TOGGLE_KEY, json!({"attr": POS})),
        ("Alt+Shift+S", ids::TOGGLE_KEY, json!({"attr": "transform:scale"})),
        ("in point to the comp's start", ids::IN_TO_COMP_START, json!({})),
        ("stretch in point to the current time", ids::STRETCH_IN, json!({})),
        ("track matte", ids::TRACK_MATTE, json!({"matte": "alpha", "source": "above"})),
        ("next blending mode", ids::BLENDING_MODE_STEP, json!({"step": 1})),
    ];
    for n in [3usize, 100, 300, 1000] {
        let mut h = H::new();
        let comp = h.comp.clone();
        let mut tl = h.bars();
        while query::comp_layers(&h.stage, &comp).len() < n {
            h.run("layer.create", json!({"comp": comp, "kind": "null"}));
        }
        let layers = query::comp_layers(&h.stage, &comp);
        for (i, l) in layers.iter().enumerate() {
            h.run("layer.shift_time", json!({"layers": [l], "delta": Time::from_seconds(0.1 + 0.01 * i as f64)}));
            let mode = ["normal", "add", "multiply"][i % 3];
            h.run("layer.set_attr", json!({"layers": [l], "attr": "blend_mode", "value": {"type": "enum", "value": mode}}));
        }
        let info = query::comp_info(&h.stage, &comp).unwrap();
        {
            let session = h.session();
            let mut s = session.lock();
            s.selected_layers = layers;
            s.set_time(&info, Time::from_seconds(5.0));
        }
        for (name, id, params) in &ops {
            let inv = Invocation::with_params(*id, params.clone());
            let mut all: Vec<_> = (0..9).map(|_| once(&mut h, &mut tl, &inv)).collect();
            all.sort_by(|a, b| a.1.total_cmp(&b.1));
            let doing = all[4].1;
            all.sort_by(|a, b| a.2.total_cmp(&b.2));
            println!("STEPS {n} layers | {name} | {} undos | {doing:.2} ms | undone in {:.2} ms", all[4].0, all[4].2);
        }
    }
}
