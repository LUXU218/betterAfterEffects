use super::*;
use bae_ui_motion::actions::ids as motion;
use serde_json::json;
#[test]
fn how_long_keyframes_for_many_layers_take() {
    for n in [3usize, 100, 300] {
        let mut h = gui();
        comp_with(&mut h, &["motion.layer.new.null"]);
        let comp = h.state().active_comp().unwrap();
        for _ in 1..n {
            let inv = Invocation::with_params("layer.create", json!({"comp": comp, "kind": "null"}));
            assert!(matches!(h.state_mut().doc.run(&inv), Outcome::Changed));
        }
        settle(&mut h);
        let layers = h.state().layers();
        assert_eq!(layers.len(), n);
        h.state().session().lock().selected_layers = layers;
        settle(&mut h);
        let toggle = || Invocation::with_params(motion::TOGGLE_KEY, json!({"attr": "transform:position"}));
        h.state_mut().dispatch(toggle());
        settle(&mut h);
        while h.state().doc.undo_state().0.is_some() && h.state().doc.undo_state().0.as_deref() != Some("New Layer") && h.state().doc.undo_state().0.as_deref() != Some("New Null Object") {
            h.state_mut().dispatch(Invocation::new(ids::UNDO));
        }
        settle(&mut h);
        h.state_mut().doc.clear_undo();
        let (mut doing, mut undoing, mut idle, mut times) = (vec![], vec![], vec![], 0);
        for _ in 0..5 {
            let t = std::time::Instant::now();
            frame(&mut h); frame(&mut h);
            idle.push(t.elapsed().as_secs_f64() * 1e3);
            let t = std::time::Instant::now();
            h.state_mut().dispatch(toggle());
            frame(&mut h); frame(&mut h);
            doing.push(t.elapsed().as_secs_f64() * 1e3);
            times = 0;
            let t = std::time::Instant::now();
            while h.state().doc.undo_state().0.is_some() {
                h.state_mut().dispatch(Invocation::new(ids::UNDO));
                times += 1;
            }
            undoing.push(t.elapsed().as_secs_f64() * 1e3);
            settle(&mut h);
        }
        let mid = |v: &mut Vec<f64>| { v.sort_by(f64::total_cmp); v[v.len() / 2] };
        println!("TIMING {n} layers: keyframes {:.1} ms (two idle frames {:.1} ms), {times} undos {:.1} ms", mid(&mut doing), mid(&mut idle), mid(&mut undoing));
    }
}
