#[test]
fn dragging_squeezed_layout_blocks_never_crashes() {
    in_own_process("squeezed_layout_drag");
}

#[gpui::test]
fn squeezed_layout_drag(cx: &mut gpui::TestAppContext) {
    use gpui::{point, px, size};
    use serde_json::json;
    if !running_alone("squeezed_layout_drag") { return; }
    let block = |id: &str, height: f32| json!({
        "id": id, "type": "block", "size": {"px": height}, "content": {"mod": "drag-probe"}
    });
    let layout = json!({"id": "root", "type": "row", "children": [
        {"id": "sidebar", "type": "column", "size": {"px": 268}, "resizable": false, "children": [
            block("brand", 46.0), block("button", 52.0),
            {"id": "lists", "type": "column", "divider": {"width": 1, "color": "border"}, "children": [
                block("heading", 34.0),
                {"id": "stack", "type": "stack", "children": [
                    {"id": "list", "type": "block", "content": {"mod": "drag-probe"}}
                ]},
                block("zero1", 0.0), block("zero2", 0.0), block("zero3", 0.0), block("zero4", 0.0), block("zero5", 0.0)
            ]},
            block("pendientes", 200.0), block("vistas", 46.0)
        ]}
    ]});
    let (view, cx) = open_window(cx, "drag-probe", "export default () => null;", layout.clone());
    for height in [800.0, 380.0, 344.0, 300.0] {
        cx.simulate_resize(size(px(900.0), px(height)));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.update(cx, |this, _| {
            for (container, count) in [("sidebar", 4), ("lists", 6)] {
                for index in 0..count {
                    for y in [-2000.0, 0.0, 2000.0] {
                        this.chrome = serde_json::from_value(layout.clone()).unwrap();
                        let parent = this.chrome.find(container).unwrap();
                        let a = &parent.children()[index];
                        let b = &parent.children()[index + 1];
                        let bounds = this.bounds.borrow();
                        let total = f32::from(bounds[&a.id].size.height + bounds[&b.id].size.height) / super::settings::zoom();
                        drop(bounds);
                        let before = serde_json::to_value(parent).unwrap();
                        this.drag = Some(super::Drag { container: container.into(), index, axis: super::Axis::Column, close: None, down: point(px(100.0), px(-9999.0)), moved: true });
                        this.drag_to(point(px(100.0), px(y)));
                        let after = this.chrome.find(container).unwrap();
                        if container == "sidebar" || total <= 48.0 {
                            assert_eq!(serde_json::to_value(after).unwrap(), before, "{container}[{index}], height {height}");
                        } else {
                            for child in &after.children()[index..=index + 1] {
                                if let Some(super::Span::Px { px }) = child.size {
                                    assert!(px >= 0.0 && px <= total, "{}: {px} out of {total}", child.id);
                                }
                            }
                        }
                    }
                }
            }
            this.drag = None;
        });
    }
}

#[test]
fn divider_hover_follows_the_pointer() {
    in_own_process("divider_hover_probe");
}

#[gpui::test]
fn divider_hover_probe(cx: &mut gpui::TestAppContext) {
    use gpui::{point, px, size};
    use serde_json::json;
    if !running_alone("divider_hover_probe") { return; }
    let layout = json!({"id": "root", "type": "row",
        "divider": {"width": 1, "color": "border", "hover": {"style": "wave", "reach": 48}},
        "children": [
            {"id": "a", "type": "block", "size": {"px": 300}, "content": {"mod": "hover-probe"}},
            {"id": "b", "type": "block", "content": {"mod": "hover-probe"}}
        ]});
    let (_view, cx) = open_window(cx, "hover-probe", "export default () => null;", layout);
    cx.simulate_resize(size(px(900.0), px(600.0)));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let near = || super::DIVIDER_NEAR.with(|m| m.borrow().get("root/0").copied().unwrap_or(-1.0));
    cx.simulate_mouse_move(point(px(700.0), px(300.0)), None, gpui::Modifiers::default());
    let far = near();
    cx.simulate_mouse_move(point(px(301.0), px(300.0)), None, gpui::Modifiers::default());
    let close = near();
    cx.simulate_mouse_move(point(px(330.0), px(300.0)), None, gpui::Modifiers::default());
    let mid = near();
    eprintln!("divider near: far={far} close={close} mid={mid}");
    assert!(far <= 0.0, "far away it stays hidden: {far}");
    assert!(close >= 0.9, "on the divider it shows: {close}");
    assert!(mid > 0.0 && mid < close, "30px away it's partly shown: {mid}");
}

