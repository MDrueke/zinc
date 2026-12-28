//! Side panels of plugins: a button shows and hides them beside the tabs they are for, the plugin's
//! tree is drawn and takes typing, and the text and the pages of the open PDF are there for it.

use std::time::Duration;

use gpui::{
    AppContext as _, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px,
    size,
};
use serde_json::{Value, json};
use zn_gpui_app::ZincApp;
use zn_test_fixtures::{EnvIsolationGuard, TempLibraryFixture};
use zn_ui_reader::register_memory_pdf;
use zn_ui_state::backend::plugin_host_ui::{PluginUiHost, dispatch_test_ui_import};
use zn_ui_state::{ActiveTab, AppState, ReaderTabInfo};
use zn_wasm_runtime::host_reader::dispatch_reader_import;

use crate::reader_find_ui::text_pdf;

const PLUGIN: &str = "chat@zinc.example";

struct Rig<'a> {
    cx: &'a mut VisualTestContext,
    app: Entity<ZincApp>,
    state: Entity<AppState>,
    _fixture: TempLibraryFixture,
    _env: EnvIsolationGuard,
}

/// The app with a PDF of `pages` pages open, and a plugin that has a panel for reader tabs.
fn rig<'a>(cx: &'a mut TestAppContext, label: &str, pages: usize) -> Rig<'a> {
    let path = format!("mem://{label}.pdf");
    register_memory_pdf(&path, text_pdf(pages));
    let fixture = TempLibraryFixture::empty(label).expect("fixture");
    let env = EnvIsolationGuard::enter(Some(&fixture));
    cx.executor().allow_parking();
    let mut app_state =
        AppState::open(Some(fixture.db_path_str().unwrap().to_owned()), false).expect("open");
    app_state.suppress_startup_connector_prompt();
    app_state.reader_tabs.push(ReaderTabInfo {
        id: "PDF1".to_owned(),
        item_key: "ITEM1".to_owned(),
        title: "A paper".to_owned(),
        file_path: Some(path),
        content_type: "application/pdf".to_owned(),
    });
    app_state.active_tab = ActiveTab::Reader("PDF1".to_owned());
    cx.update(|cx| cx.set_global(app_state.build_theme_tokens()));
    let state = cx.update(|cx| cx.new(|_| app_state));
    let st = state.clone();
    let (app, vcx) = cx.add_window_view(move |_, cx| ZincApp::new(st, cx));
    vcx.simulate_resize(size(px(1400.), px(900.)));
    vcx.run_until_parked();
    let mut rig = Rig { cx: vcx, app, state, _fixture: fixture, _env: env };
    rig.plugin_says(
        "register-side-panel",
        json!([{
            "panelId": "chat", "title": { "tag": "plain", "val": "Chat" },
            "icon": { "light": { "tag": "builtin", "val": "messages-square" } }, "side": "right",
            "defaultWidth": 360, "minWidth": 280, "tabKinds": ["reader"], "defaultOpen": false,
        }]),
    );
    rig
}

impl Rig<'_> {
    /// An `extend` call of the plugin, and the app's next look at what plugins did.
    fn plugin_says(&mut self, func: &str, args: Value) {
        let registry = self.cx.read(|cx| self.state.read(cx).plugin_extend_registry());
        registry
            .call(PLUGIN, func, args.as_array().unwrap(), &|_| true)
            .expect("handled")
            .expect("accepted");
        self.look();
    }

    fn look(&mut self) {
        self.state.update(self.cx, |st, cx| st.apply_plugin_ui_actions(cx));
        self.cx.run_until_parked();
    }

    fn shown(&mut self, selector: &'static str) -> bool {
        self.cx.debug_bounds(selector).is_some()
    }

    fn click(&mut self, selector: &'static str) {
        let bounds = self.cx.debug_bounds(selector).unwrap_or_else(|| panic!("no {selector}"));
        self.cx.simulate_click(bounds.center(), Modifiers::default());
        self.look();
    }

    fn width(&mut self) -> f32 {
        f32::from(self.cx.debug_bounds("plugin-side-panel").expect("the panel").size.width)
    }

    fn host(&self) -> PluginUiHost {
        self.cx.read(|cx| self.state.read(cx).plugin_ui_host()).expect("host")
    }

    fn instance(&self) -> u64 {
        self.cx.read(|cx| {
            self.state.read(cx).plugin_side_panels().next().expect("an open panel").instance
        })
    }

    fn push(&mut self, root: Value) {
        let tree = json!({ "root": root }).to_string();
        let update = json!({ "content": { "tag": "json", "val": tree } });
        let instance = json!(self.instance());
        dispatch_test_ui_import(&self.host(), PLUGIN, "push", &[instance, update])
            .expect("push")
            .expect("handled");
        self.look();
    }

    fn typed(&self) -> Vec<Value> {
        self.host().dialog_form(self.instance()).iter().map(|field| field.to_wit()).collect()
    }

    fn wait_for_the_pdf(&mut self) {
        for _ in 0..80 {
            self.look();
            let count = self.reader_call("get-state", json!(["PDF1"]))["primary"]["pagesCount"].clone();
            if count.as_u64().is_some() {
                return;
            }
            self.cx.executor().advance_clock(Duration::from_millis(100));
        }
        panic!("the PDF did not open");
    }

    fn reader_call(&self, func: &str, args: Value) -> Value {
        let host = self.cx.read(|cx| self.state.read(cx).plugin_reader_host()).expect("host");
        dispatch_reader_import(&host, PLUGIN, func, args.as_array().unwrap(), &|_| true)
            .expect("answered")
            .expect("handled")
    }
}

fn question_form(value: &str) -> Value {
    json!({ "type": "form", "on": { "submit": "ask" }, "children": [
        { "type": "scroll", "stickToEnd": true, "children": [
            { "type": "rich-text", "format": "markdown", "source": "**Hi** [p. 3](page:3)", "linkHandler": "link" },
        ]},
        { "type": "text-input", "name": "question", "value": value, "multiline": true },
    ]})
}

#[gpui::test]
fn the_button_shows_and_hides_the_panel_beside_its_tabs(cx: &mut TestAppContext) {
    let mut r = rig(cx, "side-panel-button", 2);
    assert!(!r.shown("plugin-side-panel"), "closed until the user or the plugin opens it");
    r.click("topbar-plugin-panel-0");
    assert!(r.shown("plugin-side-panel"));
    assert_eq!(r.width().round(), 359., "its default width with the line beside it");

    // The panel is for readers: gone beside the library, and still the same one when it comes back.
    let instance = r.instance();
    for (tab, there) in [(ActiveTab::Library, false), (ActiveTab::Reader("PDF1".to_owned()), true)] {
        r.state.update(r.cx, |st, cx| {
            st.active_tab = tab;
            cx.notify();
        });
        r.look();
        assert_eq!(r.shown("plugin-side-panel"), there);
        assert_eq!(r.shown("topbar-plugin-panel-0"), there);
    }
    assert_eq!(r.instance(), instance);

    r.click("plugin-panel-close");
    assert!(!r.shown("plugin-side-panel"));
    assert!(!r.host().owns_instance(PLUGIN, instance), "its view is gone");

    // The plugin can open it as well, and it goes when the plugin stops.
    r.plugin_says("set-side-panel-open", json!(["chat", true]));
    assert!(r.shown("plugin-side-panel"));
    let registry = r.cx.read(|cx| r.state.read(cx).plugin_extend_registry());
    registry.clear_plugin(PLUGIN);
    r.look();
    assert!(!r.shown("plugin-side-panel") && !r.shown("topbar-plugin-panel-0"));
}

#[gpui::test]
fn the_edge_changes_the_width_within_limits(cx: &mut TestAppContext) {
    let mut r = rig(cx, "side-panel-edge", 2);
    r.click("topbar-plugin-panel-0");
    for (by, width) in [(-100., 459.), (400., 279.), (-900., 899.)] {
        let edge = r.cx.debug_bounds("plugin-panel-edge").expect("edge").center();
        r.cx.simulate_mouse_down(edge, MouseButton::Left, Modifiers::default());
        let to = point(edge.x + px(by), edge.y);
        r.cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
        r.cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        r.cx.run_until_parked();
        assert_eq!(r.width().round(), width, "dragged by {by}");
    }
}

#[gpui::test]
fn a_sent_question_leaves_its_box_and_typing_survives_an_update(cx: &mut TestAppContext) {
    let mut r = rig(cx, "side-panel-typing", 2);
    r.click("topbar-plugin-panel-0");
    r.push(question_form(""));
    let panel = r.cx.debug_bounds("plugin-side-panel").unwrap();
    r.cx.simulate_click(point(panel.center().x, panel.bottom() - px(24.)), Modifiers::default());
    r.cx.simulate_input("Why");
    assert_eq!(r.typed(), [json!({ "name": "question", "value": { "tag": "text", "val": "Why" } })]);

    // An answer that comes in piece by piece does not touch what is typed.
    r.push(question_form(""));
    r.cx.simulate_input("?");
    r.cx.simulate_keystrokes("escape");
    assert!(r.shown("plugin-side-panel"), "Escape does not close a panel");
    assert_eq!(r.typed()[0]["value"]["val"], "Why?");

    r.cx.simulate_keystrokes("enter");
    assert_eq!(r.typed()[0]["value"]["val"], "");
    r.cx.simulate_input("And");
    assert_eq!(r.typed()[0]["value"]["val"], "And", "the box keeps the keyboard");
    r.push(question_form("Try this"));
    assert_eq!(r.typed()[0]["value"]["val"], "Try this", "a new value from the plugin counts");
}

#[gpui::test]
fn keys_typed_in_the_panel_do_not_reach_the_pdf(cx: &mut TestAppContext) {
    let mut r = rig(cx, "side-panel-keys", 6);
    r.wait_for_the_pdf();
    r.click("topbar-plugin-panel-0");
    r.push(question_form(""));
    let view = |r: &mut Rig<'_>| {
        let reader = r.app.read_with(r.cx, |app, cx| app.active_reader_for_test(cx));
        let reader = reader.expect("the reader");
        reader.read_with(r.cx, |v, _| {
            (v.zoom_mode_for_test().to_owned(), v.effective_zoom_for_test(), v.nav_location_for_test())
        })
    };
    let before = view(&mut r);
    let panel = r.cx.debug_bounds("plugin-side-panel").unwrap();
    r.cx.simulate_click(point(panel.center().x, panel.bottom() - px(24.)), Modifiers::default());
    let text = "0 1 2 hjkl npr s ? + - [ ]";
    let keys: Vec<&str> = text.split("").filter(|k| !k.is_empty()).collect();
    for key in keys {
        r.cx.simulate_keystrokes(if key == " " { "space" } else { key });
        r.look();
    }
    assert_eq!(r.typed()[0]["value"]["val"], text);
    assert_eq!(view(&mut r), before, "the page and its size stay");
}

#[gpui::test]
fn a_long_question_wraps_in_its_box(cx: &mut TestAppContext) {
    let mut r = rig(cx, "side-panel-wrap", 2);
    r.click("topbar-plugin-panel-0");
    r.push(question_form(""));
    let panel = r.cx.debug_bounds("plugin-side-panel").unwrap();
    r.cx.simulate_click(point(panel.center().x, panel.bottom() - px(24.)), Modifiers::default());
    let text = "one two three four five six seven eight nine ten ".repeat(3);
    r.cx.simulate_input(&text);
    r.look();
    // Up and Down go to the next row of the same line.
    let at = |r: &Rig<'_>, mark: char| r.typed()[0]["value"]["val"].as_str().unwrap().find(mark).unwrap();
    r.cx.simulate_keystrokes("up");
    r.cx.simulate_input("A");
    r.look();
    assert!((20..text.len() - 10).contains(&at(&r, 'A')), "in an upper row, not at {}", at(&r, 'A'));
    r.cx.simulate_keystrokes("down");
    r.cx.simulate_input("B");
    assert!(at(&r, 'B') > at(&r, 'A') + 10);
    // The box has grown to four rows. A click in the first one lands there.
    r.look();
    let top = r.cx.debug_bounds("plugin-side-panel").unwrap().bottom() - px(80.);
    r.cx.simulate_click(point(panel.center().x, top), Modifiers::default());
    r.cx.simulate_input("C");
    assert!((1..60).contains(&at(&r, 'C')), "in the first row, not at {}", at(&r, 'C'));
}

#[gpui::test]
fn the_plugin_reads_the_pages_and_goes_to_one(cx: &mut TestAppContext) {
    // Pages past the first 120 are read from the file only when asked for.
    let mut r = rig(cx, "side-panel-pages", 125);
    r.wait_for_the_pdf();
    let state = r.reader_call("get-state", json!(["PDF1"]));
    assert_eq!(state["primary"]["pagesCount"], 125);
    let pages = r.reader_call("get-page-text", json!(["PDF1", [0, 124, 125], false]));
    let texts: Vec<&str> = pages.as_array().unwrap().iter().map(|p| p["text"].as_str().unwrap()).collect();
    assert!(texts[0].contains("covers part of page 1."), "{texts:?}");
    assert!(texts[1].contains("covers part of page 125."), "{texts:?}");
    assert_eq!(texts[2], "", "there is no such page");
    assert_eq!((&pages[1]["pageIndex"], &pages[1]["width"]), (&json!(124), &json!(612.0)));

    r.reader_call("navigate", json!(["PDF1", { "pageIndex": 40 }, { "skipHistory": false }]));
    for _ in 0..20 {
        r.look();
        r.cx.executor().advance_clock(Duration::from_millis(50));
    }
    let state = r.reader_call("get-state", json!(["PDF1"]));
    assert_eq!((&state["primary"]["pageIndex"], &state["primary"]["pageLabel"]), (&json!(40), &json!("41")));

    // A closed document is not kept for plugins.
    r.state.update(r.cx, |st, cx| st.close_reader_tab("PDF1", cx));
    r.look();
    let host = r.cx.read(|cx| r.state.read(cx).plugin_reader_host()).unwrap();
    let gone = dispatch_reader_import(&host, PLUGIN, "get-page-text", &[json!("PDF1"), json!([0]), json!(false)], &|_| true);
    assert!(gone.is_err());
    r.app.update(r.cx, |_, cx| cx.notify());
    r.cx.run_until_parked();
}
