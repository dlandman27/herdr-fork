//! Web blocks (`{ "web": "<url>" }`): a real browser over the block. On macOS
//! a WKWebView in a clipping view beside GPUI's own, placed each frame where
//! the block was laid out; elsewhere the block only says it can't.
//!
//! Native views sit over GPUI's drawing, so nothing GPUI draws can cover a
//! page: window.rs hides the pages under open dialogs and popups.
//! Pages share the default (persistent) website data store, so logins stay
//! between launches. Each page publishes `herdr.web.<block id>` for mods.

use gpui::{AnyElement, Bounds, IntoElement, ParentElement, Pixels, Styled, Window, canvas, div};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Where a web block was laid out this frame, in window px.
struct Placed {
    url: String,
    bounds: Bounds<Pixels>,
    /// What its ancestors let show (a sliding panel, a scrolled list).
    clip: Bounds<Pixels>,
}

#[derive(Default)]
pub struct Host {
    placed: HashMap<String, Placed>,
    pages: HashMap<String, native::Page>,
    /// What each page last shared as `herdr.web.<id>`.
    published: HashMap<String, Value>,
}

pub type Shared = Rc<RefCell<Host>>;

/// The block: it measures itself and the page goes there at `sync`.
pub fn element(host: &Shared, id: &str, url: &str) -> AnyElement {
    let (host, id, url) = (host.clone(), id.to_owned(), url.to_owned());
    let measure = canvas(
        move |bounds, window, _| {
            let clip = window.content_mask().bounds;
            host.borrow_mut().placed.insert(id, Placed { url, bounds, clip });
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full();
    let el = div().size_full().relative().child(measure);
    #[cfg(not(target_os = "macos"))]
    let el = el.flex().items_center().justify_center().text_color(crate::settings::color_or_literal("dim")).child("Web blocks need macOS.");
    el.into_any_element()
}

/// After everything is laid out (the window's last element): pages for the
/// blocks placed this frame go where they were, the rest hide; pages whose
/// block is gone (`alive`: every web block in any layout) close.
pub fn sync(host: &Shared, window: &Window, alive: &HashSet<String>, covered: &dyn Fn(&str) -> bool) {
    let mut h = host.borrow_mut();
    let placed = std::mem::take(&mut h.placed);
    let gone: Vec<String> = h.pages.keys().filter(|id| !alive.contains(*id)).cloned().collect();
    for id in gone {
        if let Some(page) = h.pages.remove(&id) {
            page.close();
        }
        if h.published.remove(&id).is_some() {
            crate::mods::set_shared(key(&id), Value::Null);
        }
    }
    let Some(view) = native::host_view(window) else { return };
    for (id, p) in &placed {
        if !h.pages.contains_key(id)
            && let Some(page) = native::Page::open(&view, &p.url)
        {
            h.pages.insert(id.clone(), page);
        }
    }
    for (id, page) in h.pages.iter_mut() {
        match placed.get(id) {
            Some(p) if !covered(id) => {
                // The layout's url changed: go there (links followed since don't count).
                if page.wanted != p.url {
                    page.load(&p.url);
                    page.wanted = p.url.clone();
                }
                page.place(&view, rect(p.bounds), rect(p.clip));
            }
            _ => page.hide(),
        }
    }
}

/// A press on Herdr's own view: a page that had the keyboard gives it back
/// (GPUI's view doesn't take it on a click by itself).
pub fn pointer_down(host: &Shared) {
    for page in host.borrow().pages.values() {
        page.release_keyboard();
    }
}

/// Shares each page's url, title and loading as `herdr.web.<id>` when they change.
pub fn poll(host: &Shared) {
    let mut h = host.borrow_mut();
    let Host { pages, published, .. } = &mut *h;
    for (id, page) in pages.iter() {
        let now = page.state();
        if published.get(id) != Some(&now) {
            crate::mods::set_shared(key(id), now.clone());
            published.insert(id.clone(), now);
        }
    }
}

/// `web.back`, `web.forward`, `web.reload`, `web.navigate {url}`; `id`: the
/// block (default: the only page, else the first shown one).
pub fn run(host: &Shared, name: &str, args: &Value) -> Result<(), String> {
    let h = host.borrow();
    // `web.blur`: whichever page has the keyboard gives it back to Herdr.
    if name == "web.blur" {
        for p in h.pages.values() {
            p.release_keyboard();
        }
        return Ok(());
    }
    let page = match args.get("id").and_then(Value::as_str) {
        Some(id) => h.pages.get(id).ok_or_else(|| format!("no web block {id:?} is open"))?,
        None => {
            let mut ids: Vec<&String> = h.pages.keys().collect();
            ids.sort();
            let shown = ids.iter().find(|id| h.pages[**id].shown()).or(ids.first());
            shown.map(|id| &h.pages[*id]).ok_or("no web block is open")?
        }
    };
    match name {
        "web.back" => page.back(),
        "web.forward" => page.forward(),
        "web.reload" => page.reload(),
        "web.focus" => page.focus(),
        "web.eval" => {
            let id = args.get("id").and_then(Value::as_str).ok_or("web.eval needs id")?;
            let js = args.get("js").and_then(Value::as_str).ok_or("web.eval needs js")?;
            let seq = args.get("seq").cloned().unwrap_or(Value::Null);
            page.eval(js, eval_key(id), seq);
        }
        "web.navigate" => {
            let url = args.get("url").and_then(Value::as_str).filter(|u| !u.trim().is_empty()).ok_or("web.navigate needs url")?;
            page.load(url);
        }
        _ => return Err(format!("unknown web command {name}")),
    }
    Ok(())
}

fn key(id: &str) -> String {
    format!("herdr.web.{id}")
}

/// A copy or paste (by command name) goes to the web page that has the keyboard, if one does.
pub fn edit(command: &str) -> bool {
    native::edit(command)
}

/// Where `web.eval`'s result goes.
pub(crate) fn eval_key(id: &str) -> String {
    format!("herdr.web.{id}.eval")
}

/// x, y (from the top left), width, height.
type Rect = [f64; 4];

fn rect(b: Bounds<Pixels>) -> Rect {
    [f32::from(b.origin.x) as f64, f32::from(b.origin.y) as f64, f32::from(b.size.width) as f64, f32::from(b.size.height) as f64]
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn intersect(a: Rect, b: Rect) -> Option<Rect> {
    let (x, y) = (a[0].max(b[0]), a[1].max(b[1]));
    let (r, bottom) = ((a[0] + a[2]).min(b[0] + b[2]), (a[1] + a[3]).min(b[1] + b[3]));
    (r - x >= 1.0 && bottom - y >= 1.0).then_some([x, y, r - x, bottom - y])
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
/// A url someone typed without a scheme gets https.
fn normalize(url: &str) -> String {
    let url = url.trim();
    if url.contains("://") || url.starts_with("about:") || url.starts_with("data:") { url.to_owned() } else { format!("https://{url}") }
}

#[cfg(target_os = "macos")]
mod native {
    use super::{Rect, intersect, normalize};
    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2::{MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel};
    use objc2_app_kit::{NSBackingStoreType, NSView, NSWindow, NSWindowOrderingMode, NSWindowStyleMask, NSWorkspace};
    use objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSURL, NSURLRequest};
    use block2::RcBlock;
    use objc2::runtime::AnyObject;
    use objc2_foundation::NSError;
    use objc2_web_kit::{WKNavigationAction, WKNavigationType, WKUIDelegate, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore, WKWindowFeatures};
    use serde_json::{Value, json};

    /// Copy, paste, cut or select all, when the keyboard is in a web page: it goes to the page (Herdr's
    /// own copy and paste, ⌘C and ⌘V, would otherwise take it for a terminal). False when it isn't.
    pub fn edit(command: &str) -> bool {
        let action = match command {
            "terminal.copy" => sel!(copy:),
            "terminal.paste" => sel!(paste:),
            "edit.cut" => sel!(cut:),
            "terminal.select_all" => sel!(selectAll:),
            _ => return false,
        };
        let Some(mtm) = MainThreadMarker::new() else { return false };
        let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
        let Some(w) = app.keyWindow() else { return false };
        let Some(r) = w.firstResponder() else { return false };
        let Some(mut view) = r.downcast_ref::<NSView>().map(|v| v.retain()) else { return false };
        loop {
            if view.isKindOfClass(<WKWebView as objc2::ClassType>::class()) {
                // SAFETY: the main thread; the action goes up the responder chain from the page's own view.
                return unsafe { app.sendAction_to_from(action, None, None) };
            }
            // SAFETY: the main thread; a view's superview is a live view or none.
            match unsafe { view.superview() } {
                Some(up) => view = up,
                None => return false,
            }
        }
    }

    /// Safari's suffix: some sites turn away a user agent that doesn't look like a browser.
    const USER_AGENT_APP: &str = "Version/18.0 Safari/605.1.15";

    /// GPUI's NSView for the window.
    pub fn host_view(window: &gpui::Window) -> Option<Retained<NSView>> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let RawWindowHandle::AppKit(h) = HasWindowHandle::window_handle(window).ok()?.as_raw() else { return None };
        // SAFETY: GPUI's AppKit handle is its live NSView; retaining it keeps it valid while used.
        unsafe { Retained::retain(h.ns_view.as_ptr().cast::<NSView>()) }
    }

    thread_local! {
        /// Popups a page opened (a sign-in with Google, say): each in a small window of its own,
        /// sharing the page's session, until the page or the person closes it.
        static POPUPS: std::cell::RefCell<Vec<(Retained<NSWindow>, Retained<WKWebView>)>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    define_class!(
        /// Links that want a new window: other sites' open in the default
        /// browser; a scripted popup (window.open: sign-ins) gets a real
        /// window, so it can talk back to its opener and close itself.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "HerdrWebUIDelegate"]
        struct UiDelegate;

        unsafe impl NSObjectProtocol for UiDelegate {}

        unsafe impl WKUIDelegate for UiDelegate {
            #[unsafe(method(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
            fn create_web_view(
                &self,
                web: &WKWebView,
                config: &WKWebViewConfiguration,
                action: &WKNavigationAction,
                _features: &WKWindowFeatures,
            ) -> *mut WKWebView {
                // SAFETY: plain property reads and AppKit/WebKit calls on the main thread (delegate calls arrive there).
                unsafe {
                    let request = action.request();
                    let url = request.URL();
                    let here = web.URL().and_then(|u| u.host()).map(|h| h.to_string());
                    let there = url.as_ref().and_then(|u| u.host()).map(|h| h.to_string());
                    if action.navigationType() == WKNavigationType::LinkActivated && there.is_some() && there != here {
                        if let Some(url) = url {
                            NSWorkspace::sharedWorkspace().openURL(&url);
                        }
                        return std::ptr::null_mut();
                    }
                    let Some(mtm) = MainThreadMarker::new() else { return std::ptr::null_mut() };
                    // WebKit loads the request itself into the view made with its configuration.
                    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(520.0, 680.0));
                    let popup = WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), frame, config);
                    popup.setUIDelegate(Some(ProtocolObject::from_ref(self)));
                    let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Resizable | NSWindowStyleMask::Miniaturizable;
                    let window = NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(mtm), frame, style, NSBackingStoreType::Buffered, false);
                    window.setReleasedWhenClosed(false);
                    window.setTitle(&NSString::from_str(there.as_deref().unwrap_or("Sign in")));
                    window.setContentView(Some(&popup));
                    window.center();
                    window.makeKeyAndOrderFront(None);
                    let ptr = Retained::as_ptr(&popup) as *mut WKWebView;
                    POPUPS.with(|p| {
                        let mut p = p.borrow_mut();
                        p.retain(|(w, _)| w.isVisible());
                        p.push((window, popup));
                    });
                    ptr
                }
            }

            /// A popup's page closed itself (window.close(), as a sign-in does when it's done).
            #[unsafe(method(webViewDidClose:))]
            fn web_view_did_close(&self, web: &WKWebView) {
                POPUPS.with(|p| {
                    p.borrow_mut().retain(|(w, v)| {
                        if std::ptr::eq(&**v, web) {
                            w.close();
                            false
                        } else {
                            true
                        }
                    })
                });
            }
        }
    );

    impl UiDelegate {
        fn new(mtm: MainThreadMarker) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(());
            // SAFETY: NSObject's init.
            unsafe { msg_send![super(this), init] }
        }
    }

    pub struct Page {
        /// Clips the page to what shows of its block; a sibling just above GPUI's view.
        clip: Retained<NSView>,
        /// GPUI's view, which gets the keyboard back when the page hides.
        host: Retained<NSView>,
        web: Retained<WKWebView>,
        _ui: Retained<UiDelegate>,
        /// The layout's url (where it was sent last; links followed since don't change it).
        pub wanted: String,
        /// The clip's frame and the page's within it, as last set.
        frames: Option<(NSRect, NSRect)>,
        hidden: bool,
    }

    impl Page {
        pub fn open(host: &NSView, url: &str) -> Option<Page> {
            let mtm = MainThreadMarker::new()?;
            // SAFETY: AppKit/WebKit calls on the main thread with live objects.
            unsafe {
                let superview = host.superview()?;
                let config = WKWebViewConfiguration::new(mtm);
                config.setWebsiteDataStore(&WKWebsiteDataStore::defaultDataStore(mtm));
                config.setApplicationNameForUserAgent(Some(&NSString::from_str(USER_AGENT_APP)));
                // Sign-ins open their popup from script (after checking a popup can open at all).
                config.preferences().setJavaScriptCanOpenWindowsAutomatically(true);
                let zero = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0));
                let web = WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), zero, &config);
                let ui = UiDelegate::new(mtm);
                web.setUIDelegate(Some(ProtocolObject::from_ref(&*ui)));
                web.setAllowsBackForwardNavigationGestures(true);
                let clip = NSView::initWithFrame(NSView::alloc(mtm), zero);
                // Before macOS 14 views clip their subviews anyway.
                if clip.respondsToSelector(sel!(setClipsToBounds:)) {
                    clip.setClipsToBounds(true);
                }
                clip.setHidden(true);
                clip.addSubview(&web);
                superview.addSubview_positioned_relativeTo(&clip, NSWindowOrderingMode::Above, Some(host));
                let page = Page { clip, host: host.retain(), web, _ui: ui, wanted: url.to_owned(), frames: None, hidden: true };
                page.load(url);
                Some(page)
            }
        }

        pub fn load(&self, url: &str) {
            let Some(url) = NSURL::URLWithString(&NSString::from_str(&normalize(url))) else {
                tracing::warn!("web block: not a url: {url:?}");
                return;
            };
            // SAFETY: main thread, live view.
            unsafe { self.web.loadRequest(&NSURLRequest::requestWithURL(&url)) };
        }

        /// `bounds`/`clip`: window px from GPUI's top left.
        pub fn place(&mut self, host: &NSView, bounds: Rect, clip: Rect) {
            let Some(shown) = intersect(bounds, clip) else { return self.hide() };
            // SAFETY: main thread, live views.
            let Some(superview) = (unsafe { self.clip.superview() }) else { return };
            let height = host.bounds().size.height;
            let flipped = host.isFlipped();
            let in_host = |r: Rect| {
                let y = if flipped { r[1] } else { height - r[1] - r[3] };
                NSRect::new(NSPoint::new(r[0], y), NSSize::new(r[2], r[3]))
            };
            let outer = host.convertRect_toView(in_host(shown), Some(&superview));
            // The page within the clip (unflipped: y from the bottom).
            let inner = NSRect::new(
                NSPoint::new(bounds[0] - shown[0], (shown[1] + shown[3]) - (bounds[1] + bounds[3])),
                NSSize::new(bounds[2], bounds[3]),
            );
            if self.frames != Some((outer, inner)) {
                self.clip.setFrame(outer);
                self.web.setFrame(inner);
                self.frames = Some((outer, inner));
            }
            if self.hidden {
                self.clip.setHidden(false);
                self.hidden = false;
            }
        }

        /// If the page has the keyboard, GPUI's view gets it back.
        pub fn release_keyboard(&self) {
            if let Some(w) = self.clip.window()
                && let Some(r) = w.firstResponder()
                && let Some(r) = r.downcast_ref::<NSView>()
                && r.isDescendantOf(&self.clip)
            {
                w.makeFirstResponder(Some(&self.host));
            }
        }

        /// The page takes the keyboard.
        pub fn focus(&self) {
            if let Some(w) = self.clip.window() {
                w.makeFirstResponder(Some(&self.web));
            }
        }

        pub fn hide(&mut self) {
            if !self.hidden {
                self.release_keyboard();
                self.clip.setHidden(true);
                self.hidden = true;
            }
        }

        pub fn shown(&self) -> bool {
            !self.hidden
        }

        pub fn close(self) {
            // SAFETY: main thread, live views.
            unsafe { self.web.stopLoading() };
            self.clip.removeFromSuperview();
        }

        pub fn back(&self) {
            // SAFETY: main thread, live view.
            unsafe { self.web.goBack() };
        }

        pub fn forward(&self) {
            // SAFETY: main thread, live view.
            unsafe { self.web.goForward() };
        }

        pub fn reload(&self) {
            // SAFETY: main thread, live view.
            unsafe { self.web.reload() };
        }

        /// Runs `js` in the page; its result (a string) is shared as `key` with `seq`.
        pub fn eval(&self, js: &str, key: String, seq: Value) {
            let done = RcBlock::new(move |value: *mut AnyObject, error: *mut NSError| {
                // SAFETY: WebKit passes a live object or null to the completion handler, on the main thread.
                let out = unsafe {
                    if let Some(e) = error.as_ref() {
                        json!({ "seq": seq, "ok": false, "error": e.localizedDescription().to_string() })
                    } else {
                        let text = value.as_ref().and_then(|v| v.downcast_ref::<NSString>()).map(|s| s.to_string()).unwrap_or_default();
                        json!({ "seq": seq, "ok": true, "value": text })
                    }
                };
                crate::mods::set_shared(key.clone(), out);
            });
            // SAFETY: main thread, live view.
            unsafe { self.web.evaluateJavaScript_completionHandler(&NSString::from_str(js), Some(&done)) };
        }

        pub fn state(&self) -> Value {
            // SAFETY: main thread property reads.
            unsafe {
                let url = self.web.URL().and_then(|u| u.absoluteString()).map(|s| s.to_string());
                let title = self.web.title().map(|t| t.to_string());
                json!({
                    "url": url.unwrap_or_else(|| self.wanted.clone()),
                    "title": title.unwrap_or_default(),
                    "loading": self.web.isLoading(),
                    "canGoBack": self.web.canGoBack(),
                    "canGoForward": self.web.canGoForward(),
                })
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod native {
    use super::Rect;
    use serde_json::{Value, json};

    pub fn edit(_: &str) -> bool {
        false
    }

    pub struct View;

    pub fn host_view(_: &gpui::Window) -> Option<View> {
        None
    }

    pub struct Page {
        pub wanted: String,
    }

    impl Page {
        pub fn open(_: &View, _: &str) -> Option<Page> {
            None
        }
        pub fn load(&self, _: &str) {}
        pub fn release_keyboard(&self) {}
        pub fn focus(&self) {}
        pub fn place(&mut self, _: &View, _: Rect, _: Rect) {}
        pub fn hide(&mut self) {}
        pub fn shown(&self) -> bool {
            false
        }
        pub fn close(self) {}
        pub fn back(&self) {}
        pub fn forward(&self) {}
        pub fn reload(&self) {}
        pub fn eval(&self, _: &str, _: String, _: Value) {}
        pub fn state(&self) -> Value {
            json!({ "url": self.wanted })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_shows_only_where_its_block_is_unclipped() {
        assert_eq!(intersect([0.0, 0.0, 100.0, 50.0], [50.0, 10.0, 100.0, 100.0]), Some([50.0, 10.0, 50.0, 40.0]));
        assert_eq!(intersect([0.0, 0.0, 100.0, 50.0], [100.0, 0.0, 10.0, 10.0]), None);
    }

    #[test]
    fn eval_results_share_under_the_block() {
        assert_eq!(eval_key("dock-web-1"), "herdr.web.dock-web-1.eval");
    }

    #[test]
    fn urls_without_a_scheme_get_https() {
        assert_eq!(normalize("www.notion.so/x"), "https://www.notion.so/x");
        assert_eq!(normalize(" https://a.b "), "https://a.b");
        assert_eq!(normalize("about:blank"), "about:blank");
    }
}
