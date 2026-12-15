//! Layout nodes with `"swap": "<group>"` trade places by dragging: press in a node's top strip
//! (`grip` px, default 34) and drag it onto another node of the same group. Herdr doesn't move them
//! itself: the mod that built the layout does, told by the shared value `herdr.swap`
//! (`{group, from, to, at}`). Herdr draws the drag: a ghost of the node under the pointer, the
//! target lit, and on letting go the ghost gliding into the target's place.
use super::*;

const SETTLE: Duration = Duration::from_millis(220);

pub(super) struct NodeDrag {
    id: String,
    group: String,
    down: Point<Pixels>,
    at: Point<Pixels>,
    from: Bounds<Pixels>,
    moving: bool,
    target: Option<String>,
}

/// Letting go: the ghost glides from where it was to where it lands.
pub(super) struct NodeSettle {
    from: Bounds<Pixels>,
    to: Bounds<Pixels>,
    start: Instant,
}

fn lerp(a: Bounds<Pixels>, b: Bounds<Pixels>, t: f32) -> Bounds<Pixels> {
    let m = |x: Pixels, y: Pixels| x + (y - x) * t;
    Bounds { origin: point(m(a.origin.x, b.origin.x), m(a.origin.y, b.origin.y)), size: size(m(a.size.width, b.size.width), m(a.size.height, b.size.height)) }
}

impl AppWindow {
    /// The swappable node whose grip strip is under `at`.
    fn node_grip_at(&self, at: Point<Pixels>) -> Option<(String, String, Bounds<Pixels>)> {
        let bounds = self.bounds.borrow();
        self.chrome.walk().into_iter().filter(|n| !n.hidden).find_map(|n| {
            let group = n.swap.clone()?;
            let b = *bounds.get(&n.id)?;
            let grip = px(settings::z(n.grip.unwrap_or(34.)).into());
            (b.contains(&at) && at.y < b.origin.y + grip).then(|| (n.id.clone(), group, b))
        })
    }

    fn node_target(&self, at: Point<Pixels>) -> Option<String> {
        let d = self.node_drag.as_ref()?;
        let bounds = self.bounds.borrow();
        self.chrome.walk().into_iter()
            .filter(|n| !n.hidden && n.id != d.id && n.swap.as_deref() == Some(d.group.as_str()))
            .find(|n| bounds.get(&n.id).is_some_and(|b| b.contains(&at)))
            .map(|n| n.id.clone())
    }

    fn node_press(&mut self, at: Point<Pixels>) {
        if self.node_drag.is_none() && self.node_settle.is_none()
            && let Some((id, group, from)) = self.node_grip_at(at)
        {
            self.node_drag = Some(NodeDrag { id, group, down: at, at, from, moving: false, target: None });
        }
    }

    fn node_move(&mut self, at: Point<Pixels>, pressed: bool, cx: &mut Context<Self>) {
        let Some(d) = self.node_drag.as_mut() else { return };
        if !pressed {
            self.node_drag = None;
            cx.notify();
            return;
        }
        if !d.moving && (at.x - d.down.x).abs().max((at.y - d.down.y).abs()) < px(6.) {
            return;
        }
        d.moving = true;
        d.at = at;
        let target = self.node_target(at);
        self.node_drag.as_mut().unwrap().target = target;
        cx.notify();
    }

    /// True when it was a drag (the release is used up: no click under it).
    fn node_release(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.node_drag.take() else { return false };
        if !d.moving {
            return false;
        }
        let ghost = Bounds { origin: d.from.origin + (d.at - d.down), size: d.from.size };
        let to = d.target.as_ref().and_then(|t| self.bounds.borrow().get(t).copied());
        if let Some(target) = &d.target {
            let at = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|t| t.as_millis() as u64).unwrap_or(0);
            mods::set_shared("herdr.swap".into(), json!({ "group": d.group, "from": d.id, "to": target, "at": at }));
        }
        self.node_settle = Some(NodeSettle { from: ghost, to: to.unwrap_or(d.from), start: Instant::now() });
        cx.notify();
        true
    }

    pub(super) fn node_drag_layer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let accent = c("accent");
        let ghost_at = |b: Bounds<Pixels>| div().absolute().left(b.origin.x).top(b.origin.y).w(b.size.width).h(b.size.height)
            .rounded(settings::z(18.)).bg(accent.opacity(0.10)).border_2().border_color(accent.opacity(0.7)).shadow_lg();
        let mut kids: Vec<AnyElement> = Vec::new();
        if let Some(d) = self.node_drag.as_ref().filter(|d| d.moving) {
            if let Some(t) = d.target.as_ref().and_then(|t| self.bounds.borrow().get(t).copied()) {
                kids.push(div().absolute().left(t.origin.x).top(t.origin.y).w(t.size.width).h(t.size.height)
                    .rounded(settings::z(18.)).bg(accent.opacity(0.08)).border_1().border_color(accent.opacity(0.5)).into_any_element());
            }
            kids.push(ghost_at(Bounds { origin: d.from.origin + (d.at - d.down), size: d.from.size }).into_any_element());
        }
        if let Some(s) = &self.node_settle {
            let t = (s.start.elapsed().as_secs_f32() / SETTLE.as_secs_f32()).min(1.);
            if t >= 1. {
                self.node_settle = None;
            } else {
                let e = 1. - (1. - t).powi(3); // ease out
                kids.push(ghost_at(lerp(s.from, s.to, e)).opacity(1. - 0.6 * e).into_any_element());
                window.request_animation_frame();
            }
        }
        let dragging = self.node_drag.as_ref().is_some_and(|d| d.moving);
        let this = cx.entity().downgrade();
        div().id("node-drag-layer").absolute().inset_0()
            .when(dragging, |d| d.occlude().cursor(CursorStyle::ClosedHand))
            .children(kids)
            .child(canvas(|_, _, _| {}, move |_, _, window, _| {
                let t = this.clone();
                window.on_mouse_event(move |ev: &MouseDownEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && ev.button == MouseButton::Left {
                        let _ = t.update(cx, |this, _| this.node_press(ev.position));
                    }
                });
                let t = this.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = t.update(cx, |this, cx| this.node_move(ev.position, ev.pressed_button == Some(MouseButton::Left), cx));
                    }
                });
                let t = this.clone();
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && ev.button == MouseButton::Left
                        && t.update(cx, |this, cx| this.node_release(cx)).unwrap_or(false)
                    { cx.stop_propagation(); }
                });
            }).absolute().size_full())
            .into_any_element()
    }
}
