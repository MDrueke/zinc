//! Side panels of plugins (`extend.register-side-panel`): which are open, and what their plugin
//! hears about them. The app docks each one beside the tab on screen.

use gpui::Context;
use serde_json::{json, Value};
use zn_wasm_runtime::host_extend::SharedExtendRegistry;
use zn_wasm_runtime::host_ui::{default_ui_text, InstanceId, PluginUiHost};
use zn_wasm_runtime::PluginHostRuntime;

use crate::backend::AppState;
use crate::types::ActiveTab;

/// Narrowest and widest a panel can be, whatever its plugin asks for.
const WIDTH_MIN: f32 = 200.;
const WIDTH_MAX: f32 = 900.;

/// One open side panel.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginSidePanel {
    pub plugin_id: String,
    pub panel_id: String,
    /// The view its plugin fills (`ui.instance-id`).
    pub instance: InstanceId,
    /// Docked on the left instead of the right.
    pub left: bool,
    pub width: f32,
    min_width: f32,
    /// The tabs it is shown beside: "library", "reader".
    tab_kinds: Vec<String>,
    /// What its plugin was last told about the tab (`view-context.params`).
    params: Value,
}

/// The button that shows or hides a side panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginSidePanelButton {
    pub plugin_id: String,
    pub panel_id: String,
    pub title: String,
    /// One of Zinc's own icons.
    pub icon: String,
    pub open: bool,
    tab_kinds: Vec<String>,
}

/// `tabKinds` of a registration; empty means the library only.
fn tab_kinds(reg: &Value) -> Vec<String> {
    let kinds: Vec<String> = reg
        .get("tabKinds")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|kind| kind.as_str().map(str::to_owned))
        .collect();
    if kinds.is_empty() { vec!["library".to_owned()] } else { kinds }
}

/// What the app keeps about side panels.
#[derive(Default)]
pub(super) struct PluginSidePanels {
    open: Vec<PluginSidePanel>,
    buttons: Vec<PluginSidePanelButton>,
    /// The registrations `open` and `buttons` were made from (`ExtendRegistry::revision`).
    registry_seen: Option<u64>,
    /// The plugin content last drawn (`PluginUiHost::surface_revision`).
    surface_seen: u64,
}

impl PluginSidePanel {
    fn from_registration(plugin: &str, id: &str, reg: &Value, instance: InstanceId) -> Self {
        let size = |key: &str, default: f32| {
            reg.get(key).and_then(Value::as_f64).map_or(default, |v| v as f32)
        };
        let min_width = size("minWidth", WIDTH_MIN).clamp(WIDTH_MIN, WIDTH_MAX);
        Self {
            plugin_id: plugin.to_owned(),
            panel_id: id.to_owned(),
            instance,
            left: reg.get("side").and_then(Value::as_str) == Some("left"),
            width: size("defaultWidth", 340.).clamp(min_width, WIDTH_MAX),
            min_width,
            tab_kinds: tab_kinds(reg),
            params: Value::Null,
        }
    }

    fn shown_beside(&self, tab_kind: &str) -> bool {
        self.tab_kinds.iter().any(|kind| kind == tab_kind)
    }
}

impl AppState {
    /// The panels to draw beside the tab on screen, oldest first.
    pub fn plugin_side_panels(&self) -> impl Iterator<Item = &PluginSidePanel> {
        let kind = self.panel_tab_kind();
        self.plugin_side_panels.open.iter().filter(move |panel| panel.shown_beside(kind))
    }

    /// The buttons of the panels that can be shown beside the tab on screen.
    pub fn plugin_side_panel_buttons(&self) -> impl Iterator<Item = &PluginSidePanelButton> {
        let kind = self.panel_tab_kind();
        self.plugin_side_panels
            .buttons
            .iter()
            .filter(move |button| button.tab_kinds.iter().any(|k| k == kind))
    }

    /// The width the panels take away from the tab on screen.
    pub fn plugin_side_panels_width(&self) -> f32 {
        self.plugin_side_panels().map(|panel| panel.width).sum()
    }

    fn panel_tab_kind(&self) -> &'static str {
        match &self.active_tab {
            ActiveTab::Library => "library",
            ActiveTab::Reader(_) => "reader",
            _ => "",
        }
    }

    /// `view-context.params` of a side panel, without its `side`.
    fn side_panel_params(&self) -> Value {
        let (tab_id, item) = match &self.active_tab {
            ActiveTab::Reader(id) => (
                id.as_str(),
                self.reader_tabs.iter().find(|tab| &tab.id == id).map(|tab| tab.item_key.clone()),
            ),
            _ => ("library", self.selected_keys.first().cloned()),
        };
        json!({
            "window": 1,
            "tabType": self.panel_tab_kind(),
            "tabID": tab_id,
            "itemKey": item,
            "libraryID": self.library_id,
        })
    }

    /// Opens and closes panels as plugins ask, and tells an open one when another tab or item is
    /// on screen. Does nothing while plugin code holds the runtime; the next call catches up.
    pub(super) fn sync_plugin_side_panels(&mut self, cx: &mut Context<Self>) {
        let Some((registry, ui)) = self
            .plugin_host
            .try_lock()
            .ok()
            .map(|host| (host.extend_registry(), host.plugin_ui_host()))
        else {
            return;
        };
        let revision = registry.lock().revision();
        let mut changed = false;
        let open = &self.plugin_side_panels.open;
        if self.plugin_side_panels.registry_seen != Some(revision)
            || open.iter().any(|panel| !ui.owns_instance(&panel.plugin_id, panel.instance))
        {
            self.plugin_side_panels.registry_seen = Some(revision);
            changed = self.open_and_close_side_panels(&registry, &ui);
        }
        // What a plugin pushed, or returned from a call, waits to be drawn.
        let surface = ui.surface_revision();
        if self.plugin_side_panels.surface_seen != surface {
            self.plugin_side_panels.surface_seen = surface;
            changed = true;
        }

        let kind = self.panel_tab_kind();
        let params = self.side_panel_params();
        for panel in &mut self.plugin_side_panels.open {
            if panel.params == params || !panel.shown_beside(kind) {
                continue;
            }
            let call = if panel.params.is_null() { "mount" } else { "update-context" };
            panel.params = params.clone();
            let theme = ui.theme_info_json();
            let mut params = params.clone();
            params["side"] = json!(if panel.left { "left" } else { "right" });
            let context = json!({
                "view": panel.panel_id,
                "surface": "side-panel",
                "params": params.to_string(),
                "theme": theme["mode"].as_str().unwrap_or("light"),
                "width": panel.width,
                "locale": theme["locale"].as_str().unwrap_or("en-US"),
            });
            PluginHostRuntime::queue_calls(
                &self.plugin_host,
                &panel.plugin_id,
                Some(panel.instance),
                vec![("ui-events", call, vec![json!(panel.instance), context])],
            );
        }
        if changed {
            cx.notify();
        }
    }

    /// Follows the registrations. `true` when a panel or a button changed.
    fn open_and_close_side_panels(
        &mut self,
        registry: &SharedExtendRegistry,
        ui: &PluginUiHost,
    ) -> bool {
        let registered: Vec<(String, String, Value, bool)> = {
            let registry = registry.lock();
            registry
                .side_panels()
                .list()
                .iter()
                .map(|panel| {
                    let open = registry.side_panel_open(&panel.plugin, &panel.id) == Some(true);
                    (panel.plugin.clone(), panel.id.clone(), panel.reg.clone(), open)
                })
                .collect()
        };
        let title = |reg: &Value| reg.get("title").map(default_ui_text).unwrap_or_default();
        let buttons: Vec<PluginSidePanelButton> = registered
            .iter()
            .map(|(plugin, id, reg, open)| PluginSidePanelButton {
                plugin_id: plugin.clone(),
                panel_id: id.clone(),
                title: title(reg),
                icon: (reg.pointer("/icon/light/tag").and_then(Value::as_str) == Some("builtin"))
                    .then(|| reg.pointer("/icon/light/val").and_then(Value::as_str))
                    .flatten()
                    .unwrap_or("panel-right")
                    .to_owned(),
                open: *open,
                tab_kinds: tab_kinds(reg),
            })
            .collect();
        let mut changed = buttons != self.plugin_side_panels.buttons;
        self.plugin_side_panels.buttons = buttons;

        let (kept, gone): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.plugin_side_panels.open).into_iter().partition(|panel| {
                registered.iter().any(|(plugin, id, _, open)| {
                    *open && *plugin == panel.plugin_id && *id == panel.panel_id
                })
                    // A plugin that was restarted has lost its views.
                    && ui.owns_instance(&panel.plugin_id, panel.instance)
            });
        self.plugin_side_panels.open = kept;
        for panel in gone {
            changed = true;
            if let Some(delivery) = ui.close_panel(panel.instance) {
                self.deliver_plugin_ui(delivery);
            }
        }
        for (plugin, id, reg, _) in registered.iter().filter(|(.., open)| *open) {
            let is_open =
                |panel: &PluginSidePanel| panel.plugin_id == *plugin && panel.panel_id == *id;
            if self.plugin_side_panels.open.iter().any(is_open) {
                continue;
            }
            changed = true;
            let mut panel = PluginSidePanel::from_registration(plugin, id, reg, 0);
            panel.instance = ui.open_panel(plugin, &title(reg), panel.width);
            self.plugin_side_panels.open.push(panel);
        }
        changed
    }

    /// The user pressed the button of a panel.
    pub fn show_plugin_side_panel(
        &mut self,
        plugin_id: &str,
        panel_id: &str,
        open: bool,
        cx: &mut Context<Self>,
    ) {
        // An error means the plugin has just stopped, and its panel goes with it.
        let registry = self.plugin_extend_registry();
        let _ = registry.lock().set_side_panel_open(plugin_id, panel_id, open);
        self.sync_plugin_side_panels(cx);
    }

    /// The user closed a panel with its cross.
    pub fn close_plugin_side_panel(&mut self, instance: InstanceId, cx: &mut Context<Self>) {
        let panel = self.plugin_side_panels.open.iter().find(|p| p.instance == instance);
        if let Some((plugin, id)) = panel.map(|p| (p.plugin_id.clone(), p.panel_id.clone())) {
            self.show_plugin_side_panel(&plugin, &id, false, cx);
        }
    }

    /// The user dragged the edge of a panel.
    pub fn resize_plugin_side_panel(
        &mut self,
        instance: InstanceId,
        width: f32,
        cx: &mut Context<Self>,
    ) {
        if let Some(panel) = self.plugin_side_panels.open.iter_mut().find(|p| p.instance == instance) {
            let width = width.clamp(panel.min_width, WIDTH_MAX);
            if (panel.width - width).abs() > 0.1 {
                panel.width = width;
                cx.notify();
            }
        }
    }
}
