//! The columns of the Project panel's list.

use super::*;

/// A frame of the panel, and what it draws.
fn drawn(
    h: &Harness,
    panel: &mut ProjectPanel,
    events: Vec<Event>,
) -> Vec<egui::epaint::ClippedShape> {
    let mut requests = PanelRequests::default();
    let id = PanelId::new("project");
    let raw = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(700.0, 900.0))),
        events,
        ..Default::default()
    };
    let mut out = h.ctx.run_ui(raw, |ui| {
        let (stage, author, resources) = (&h.stage, &h.author, &h.resources);
        let mut cx = PanelContext::new(&id, "project", stage, author, resources, &mut requests);
        panel.ui(ui, &mut cx);
    });
    out.textures_delta.clear();
    out.shapes
}

/// Where each text that begins with `with` is, and where it is cut off.
fn texts(shapes: &[egui::epaint::ClippedShape], with: &str) -> Vec<(String, Rect, Rect)> {
    let text = |s: &egui::epaint::ClippedShape| match &s.shape {
        egui::Shape::Text(t) if t.galley.text().starts_with(with) => {
            let place = t.galley.rect.translate(t.pos.to_vec2());
            Some((t.galley.text().to_owned(), place, s.clip_rect))
        }
        _ => None,
    };
    shapes.iter().filter_map(text).collect()
}

/// Folders 60 deep: each goes on as far as the one before, until there is just room for some
/// letters; nothing of a name's column is over the next one (it was over Type), and no row is
/// without its name. What is not there is said beside the pointer. The column is dragged wider,
/// and stays so.
#[test]
fn names_deep_in_folders_stay_in_their_column() {
    let mut h = Harness::new();
    let mut parent = json!(null);
    for i in 1..=60 {
        let folder = json!({"name": format!("Level {i}"), "parent": parent});
        parent = h.run("folder.create", folder)["path"].clone();
    }
    let mut panel = ProjectPanel::default();
    drawn(&h, &mut panel, Vec::new());
    let shapes = drawn(&h, &mut panel, Vec::new());
    let of_type = texts(&shapes, "Type")[0].1.left();
    let names = texts(&shapes, "Level");
    let kinds = texts(&shapes, "Folder").len();
    assert!(names.len() > 20 && names.len() == kinds, "{}", names.len());
    let steps: Vec<f32> = (names.windows(2).map(|p| p[1].1.left() - p[0].1.left())).collect();
    let far = steps
        .iter()
        .take_while(|s| (**s - 19.0).abs() < 0.1)
        .count();
    assert!(far > 0, "{steps:?}");
    assert!(steps[far] > 0.0 && steps[far] < 19.0, "{steps:?}");
    assert!(steps[far + 1..].iter().all(|s| s.abs() < 0.1), "{steps:?}");
    for (name, place, cut) in &names {
        assert!(cut.right() < of_type && place.right() < of_type, "{name}");
        assert!(place.width() > 20.0, "{name} has {}", place.width());
    }

    // Beside the pointer.
    let deep = names[14].1.center();
    let whole = "Level 1 ▸ Level 2 ▸ Level 3 ▸ ";
    drawn(&h, &mut panel, vec![Event::PointerMoved(deep)]);
    let mut said = Vec::new();
    for _ in 0..120 {
        said = texts(&drawn(&h, &mut panel, Vec::new()), whole);
        if !said.is_empty() {
            break;
        }
    }
    assert!(said[0].0.ends_with("▸ Level 15"), "{said:?}");

    // By the edge of the header, 200 points.
    let label = texts(&shapes, "Name")[0].1;
    let edge = names[0].2.right() + 1.0;
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let from = pos2(edge, label.center().y);
    let to = from + vec2(200.0, 0.0);
    drawn(&h, &mut panel, vec![Event::PointerMoved(from)]);
    drawn(&h, &mut panel, vec![button(from, true)]);
    drawn(
        &h,
        &mut panel,
        vec![Event::PointerMoved(from + vec2(90.0, 0.0))],
    );
    drawn(&h, &mut panel, vec![Event::PointerMoved(to)]);
    drawn(&h, &mut panel, vec![button(to, false)]);
    let shapes = drawn(&h, &mut panel, Vec::new());
    let moved = texts(&shapes, "Type")[0].1.left() - of_type;
    assert!((moved - 200.0).abs() < 1.0, "{moved}");
    // There is room for more folders now.
    let names = texts(&shapes, "Level");
    let steps = names.windows(2).map(|p| p[1].1.left() - p[0].1.left());
    let now = steps.take_while(|s| (s - 19.0).abs() < 0.1).count();
    assert!(now > far + 8, "{far}, then {now}");
    let width = panel.save_state().unwrap()["widths"]["Name"]
        .as_f64()
        .unwrap();
    assert!((width - 303.0).abs() < 1.0, "{width}");
}

/// The edge of a column is dragged as far as the hand went, also where a frame takes so long
/// that the press, the way and the release are all in the next one.
#[test]
fn a_column_is_dragged_in_a_slow_frame() {
    for (what, at_once) in [("slowly", false), ("in one frame", true)] {
        let mut h = Harness::new();
        h.run("folder.create", json!({"name": "Level 1"}));
        bae_ui::clicks::split_passes(&h.ctx);
        let mut panel = ProjectPanel::default();
        drawn(&h, &mut panel, Vec::new());
        let shapes = drawn(&h, &mut panel, Vec::new());
        let of_type = texts(&shapes, "Type")[0].1.left();
        let from = pos2(
            texts(&shapes, "Level")[0].2.right() + 1.0,
            texts(&shapes, "Name")[0].1.center().y,
        );
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let mut events = vec![Event::PointerMoved(from), button(from, true)];
        let way = (1..=10).map(|i| from + vec2(17.0 * i as f32, 0.0));
        events.extend(way.map(Event::PointerMoved));
        events.push(button(from + vec2(170.0, 0.0), false));
        if at_once {
            drawn(&h, &mut panel, events);
        } else {
            for event in events {
                drawn(&h, &mut panel, vec![event]);
            }
        }
        for _ in 0..3 {
            drawn(&h, &mut panel, Vec::new());
        }
        let shapes = drawn(&h, &mut panel, Vec::new());
        let moved = texts(&shapes, "Type")[0].1.left() - of_type;
        assert!((moved - 170.0).abs() < 1.0, "{what}: {moved}");
    }
}
