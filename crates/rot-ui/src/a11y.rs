use accesskit::{
    Action, ActionRequest, ActivationHandler, DeactivationHandler, Node, NodeId, Rect,
    Role as AkRole, Toggled, TreeId, TreeInfo, TreeUpdate,
};
use smithay_client_toolkit::reexports::calloop::channel::Sender;

use crate::ui::{AccessDelta, AccessNode, Ui};
use crate::widget::{Role, WidgetId};
use crate::widgets::SortDir;

pub(crate) enum Msg {
    Activate,
    Action(ActionRequest),
}

struct Activate(Sender<Msg>);
impl ActivationHandler for Activate {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        let _ = self.0.send(Msg::Activate);
        None
    }
}

struct Act(Sender<Msg>);
impl accesskit::ActionHandler for Act {
    fn do_action(&mut self, r: ActionRequest) {
        let _ = self.0.send(Msg::Action(r));
    }
}

struct Deactivate;
impl DeactivationHandler for Deactivate {
    fn deactivate_accessibility(&mut self) {}
}

pub(crate) struct A11y {
    adapter: accesskit_unix::Adapter,
    title: String,

    synced: bool,
}

const WINDOW: NodeId = NodeId(0);

const SUB_BASE: u64 = 1 << 63;

fn node_id(w: WidgetId) -> NodeId {
    NodeId(w.raw() + 1)
}

fn sub_id(owner: WidgetId, k: u32) -> NodeId {
    NodeId(SUB_BASE | (u64::from(owner.index) << 24) | u64::from(k & 0xFF_FFFF))
}

impl A11y {
    pub fn new(tx: Sender<Msg>, title: &str) -> A11y {
        A11y {
            adapter: accesskit_unix::Adapter::new(Activate(tx.clone()), Act(tx), Deactivate),
            title: title.to_string(),
            synced: false,
        }
    }

    pub fn focus_changed(&mut self, focused: bool) {
        self.adapter.update_window_focus_state(focused);
    }

    pub fn activate(&mut self, ui: &mut Ui) {
        let title = self.title.clone();
        self.synced = true;
        self.adapter.update_if_active(|| full(ui, &title));
    }

    pub fn update(&mut self, ui: &mut Ui) {
        if !ui.access_pending() {
            return;
        }
        if self.synced {
            self.adapter.update_if_active(|| delta(ui));
        } else {
            self.activate(ui);
        }
    }

    pub fn action(ui: &mut Ui, r: &ActionRequest) -> bool {
        let tree = ui.access_tree();
        let Some(n) = tree.iter().find(|n| node_id(n.id) == r.target_node) else {
            return false;
        };
        match r.action {
            Action::Focus if n.focusable => ui.set_focus(Some(n.id)),
            Action::Click => ui.activate(n.id),
            _ => return false,
        }
        true
    }
}

fn full(ui: &mut Ui, title: &str) -> TreeUpdate {
    let scale = f64::from(ui.scale());
    let tree = ui.access_tree();
    ui.reset_access();
    let mut window = Node::new(AkRole::Window);
    window.set_label(title.to_string());
    if let Some(root) = tree.first() {
        window.push_child(node_id(root.id));
    }
    let mut nodes = Vec::with_capacity(tree.len() + 1);
    nodes.push((WINDOW, window));
    for n in &tree {
        export(n, scale, &mut nodes);
    }
    TreeUpdate {
        nodes,
        tree: Some(TreeInfo {
            root: WINDOW,
            toolkit_name: Some("rot-ui".into()),
            toolkit_version: Some(env!("CARGO_PKG_VERSION").into()),
        }),
        tree_id: TreeId::ROOT,
        focus: ui.focused().map_or(WINDOW, node_id),
    }
}

fn delta(ui: &mut Ui) -> TreeUpdate {
    let scale = f64::from(ui.scale());
    let d = ui.take_access().unwrap_or(AccessDelta {
        nodes: Vec::new(),
        focus: ui.focused(),
    });
    let mut nodes = Vec::with_capacity(d.nodes.len());
    for n in &d.nodes {
        export(n, scale, &mut nodes);
    }
    TreeUpdate {
        nodes,
        tree: None,
        tree_id: TreeId::ROOT,
        focus: d.focus.map_or(WINDOW, node_id),
    }
}

fn export(n: &AccessNode, scale: f64, nodes: &mut Vec<(NodeId, Node)>) {
    let mut sub = 0u32;
    let mut next = || {
        sub += 1;
        sub_id(n.id, sub)
    };
    {
        let a = &n.access;
        let role = match a.role {
            Role::Group => AkRole::GenericContainer,
            Role::Label => AkRole::Label,
            Role::Button => AkRole::Button,
            Role::CheckBox => AkRole::CheckBox,
            Role::TextInput => AkRole::TextInput,
            Role::MultilineTextInput => AkRole::MultilineTextInput,
            Role::PasswordInput => AkRole::PasswordInput,
            Role::List => AkRole::ListBox,
            Role::ListItem => AkRole::ListBoxOption,
            Role::ScrollView => AkRole::ScrollView,
            Role::Separator => AkRole::Splitter,
            Role::RadioButton => AkRole::RadioButton,
            Role::Switch => AkRole::Switch,
            Role::Slider => AkRole::Slider,
            Role::SpinButton => AkRole::SpinButton,
            Role::ComboBox => AkRole::ComboBox,
            Role::Menu => AkRole::Menu,
            Role::MenuBar => AkRole::MenuBar,
            Role::MenuItem => AkRole::MenuItem,
            Role::ScrollBar => AkRole::ScrollBar,
            Role::Tooltip => AkRole::Tooltip,
            Role::Dialog => AkRole::Dialog,
            Role::Table => AkRole::Table,
            Role::TabList => AkRole::TabList,
            Role::Image => AkRole::Image,
            Role::ProgressIndicator => AkRole::ProgressIndicator,
            Role::Meter => AkRole::Meter,
            Role::Figure => AkRole::Figure,
            Role::Status => AkRole::Status,
            Role::Toolbar => AkRole::Toolbar,
            Role::SearchInput => AkRole::SearchInput,
            Role::Navigation => AkRole::Navigation,
        };
        let mut node = Node::new(role);
        let b = n.bounds;
        node.set_bounds(Rect {
            x0: f64::from(b.x0) * scale,
            y0: f64::from(b.y0) * scale,
            x1: f64::from(b.x1) * scale,
            y1: f64::from(b.y1) * scale,
        });
        if let Some(l) = &a.label {
            node.set_label(l.clone());
        }
        if let Some(v) = &a.value {
            node.set_value(v.clone());
        }
        if let Some(t) = a.toggled {
            node.set_toggled(if t { Toggled::True } else { Toggled::False });
        }
        if a.disabled {
            node.set_disabled();
        }
        if n.focusable {
            node.add_action(Action::Focus);
        }
        if matches!(a.role, Role::Button | Role::CheckBox | Role::Switch) {
            node.add_action(Action::Click);
        }
        for c in &n.children {
            node.push_child(node_id(*c));
        }
        for (label, selected, rb) in &a.items {
            let id = next();

            let buttons = matches!(a.role, Role::Toolbar | Role::Navigation | Role::Status);
            let mut item = Node::new(if buttons {
                AkRole::Button
            } else {
                AkRole::ListBoxOption
            });
            item.set_label(label.clone());
            if buttons {
                if *selected {
                    item.set_toggled(Toggled::True);
                }
            } else {
                item.set_selected(*selected);
            }
            let (x0, x1) = if buttons {
                (rb.x0, rb.x1)
            } else {
                (b.x0, b.x1)
            };
            item.set_bounds(Rect {
                x0: f64::from(x0) * scale,
                y0: f64::from(rb.y0) * scale,
                x1: f64::from(x1) * scale,
                y1: f64::from(rb.y1) * scale,
            });
            node.push_child(id);
            nodes.push((id, item));
        }
        if let Some(t) = &a.table {
            node.set_row_count(t.rows);
            node.set_column_count(t.columns);
            let rect = |b: &crate::Bounds| Rect {
                x0: f64::from(b.x0) * scale,
                y0: f64::from(b.y0) * scale,
                x1: f64::from(b.x1) * scale,
                y1: f64::from(b.y1) * scale,
            };

            let hid = next();
            let mut hrow = Node::new(AkRole::Row);
            hrow.set_row_index(0);
            for h in &t.header {
                let id = next();
                let mut c = Node::new(AkRole::ColumnHeader);
                c.set_label(h.title.clone());
                c.set_column_index(h.column);
                c.set_bounds(rect(&h.bounds));
                match h.sort {
                    Some(SortDir::Asc) => c.set_sort_direction(accesskit::SortDirection::Ascending),
                    Some(SortDir::Desc) => {
                        c.set_sort_direction(accesskit::SortDirection::Descending)
                    }
                    None => {}
                }
                hrow.push_child(id);
                nodes.push((id, c));
            }
            node.push_child(hid);
            nodes.push((hid, hrow));
            for r in &t.body {
                let rid = next();
                let mut rn = Node::new(AkRole::Row);
                rn.set_row_index(r.index + 1);
                rn.set_selected(r.selected);
                if let Some(l) = r.level {
                    rn.set_level(l);
                }
                if let Some(e) = r.expanded {
                    rn.set_expanded(e);
                }
                rn.set_bounds(rect(&r.bounds));
                for c in &r.cells {
                    let cid = next();
                    let mut cn = Node::new(AkRole::Cell);
                    cn.set_label(c.text.clone());
                    cn.set_row_index(r.index + 1);
                    cn.set_column_index(c.column);
                    cn.set_bounds(rect(&c.bounds));
                    rn.push_child(cid);
                    nodes.push((cid, cn));
                }
                node.push_child(rid);
                nodes.push((rid, rn));
            }
        }
        nodes.push((node_id(n.id), node));
    }
}
