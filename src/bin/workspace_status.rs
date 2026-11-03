use std::{collections::HashMap, error::Error, io::Write};

use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, event_created_child,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_output::{self, WlOutput},
        wl_registry::WlRegistry,
    },
};
use wayland_protocols::ext::workspace::v1::client::{
    ext_workspace_group_handle_v1::{self, ExtWorkspaceGroupHandleV1},
    ext_workspace_handle_v1::{self, ExtWorkspaceHandleV1},
    ext_workspace_manager_v1::{self, ExtWorkspaceManagerV1},
};

const MANAGER_VERSION: u32 = 1;
const OUTPUT_VERSION: u32 = 4;
const NO_WORKSPACE_ACTIVE: i64 = -1;
const ACTIVATE_COMMAND: &str = "activate";

struct WorkspaceInfo {
    handle: ExtWorkspaceHandleV1,
}

struct GroupInfo {
    handle: ExtWorkspaceGroupHandleV1,
    output_ids: Vec<wayland_client::backend::ObjectId>,
    workspaces: Vec<WorkspaceInfo>,
}

#[derive(Default)]
struct State {
    output_names: HashMap<wayland_client::backend::ObjectId, String>,
    workspace_active: HashMap<wayland_client::backend::ObjectId, bool>,
    groups: Vec<GroupInfo>,
    report_pending: bool,
}

impl State {
    fn is_active(&self, workspace: &WorkspaceInfo) -> bool {
        self.workspace_active
            .get(&workspace.handle.id())
            .copied()
            .unwrap_or(false)
    }
}

impl State {
    fn report(&self) {
        let mut stdout = std::io::stdout().lock();
        for group in &self.groups {
            let active = group
                .workspaces
                .iter()
                .position(|workspace| self.is_active(workspace))
                .map_or(NO_WORKSPACE_ACTIVE, |index| index as i64);
            for output_id in &group.output_ids {
                let name = self
                    .output_names
                    .get(output_id)
                    .cloned()
                    .unwrap_or_default();
                let _ = writeln!(
                    stdout,
                    "workspaces {name} {} {active}",
                    group.workspaces.len()
                );
            }
        }
        let _ = writeln!(stdout, "done");
        let _ = stdout.flush();
    }

    fn workspace_on_output(&self, output_name: &str, index: usize) -> Option<ExtWorkspaceHandleV1> {
        self.groups
            .iter()
            .filter(|group| {
                group.output_ids.iter().any(|id| {
                    self.output_names
                        .get(id)
                        .is_some_and(|name| name == output_name)
                })
            })
            .find_map(|group| {
                group
                    .workspaces
                    .get(index)
                    .map(|workspace| workspace.handle.clone())
            })
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wayland_client::protocol::wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlOutput, ()> for State {
    fn event(
        state: &mut Self,
        output: &WlOutput,
        event: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event {
            state.output_names.insert(output.id(), name);
        }
    }
}

impl Dispatch<ExtWorkspaceManagerV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ExtWorkspaceManagerV1,
        event: ext_workspace_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_workspace_manager_v1::Event::WorkspaceGroup { workspace_group } => {
                state.groups.push(GroupInfo {
                    handle: workspace_group,
                    output_ids: Vec::new(),
                    workspaces: Vec::new(),
                });
            }
            ext_workspace_manager_v1::Event::Done => state.report_pending = true,
            _ => {}
        }
    }

    event_created_child!(State, ExtWorkspaceManagerV1, [
        ext_workspace_manager_v1::EVT_WORKSPACE_GROUP_OPCODE => (ExtWorkspaceGroupHandleV1, ()),
        ext_workspace_manager_v1::EVT_WORKSPACE_OPCODE => (ExtWorkspaceHandleV1, ()),
    ]);
}

impl Dispatch<ExtWorkspaceGroupHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        group: &ExtWorkspaceGroupHandleV1,
        event: ext_workspace_group_handle_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(info) = state.groups.iter_mut().find(|info| info.handle == *group) else {
            return;
        };
        match event {
            ext_workspace_group_handle_v1::Event::OutputEnter { output } => {
                info.output_ids.push(output.id());
            }
            ext_workspace_group_handle_v1::Event::OutputLeave { output } => {
                info.output_ids.retain(|id| *id != output.id());
            }
            ext_workspace_group_handle_v1::Event::WorkspaceEnter { workspace } => {
                info.workspaces.push(WorkspaceInfo { handle: workspace });
            }
            ext_workspace_group_handle_v1::Event::WorkspaceLeave { workspace } => {
                info.workspaces
                    .retain(|candidate| candidate.handle != workspace);
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtWorkspaceHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        workspace: &ExtWorkspaceHandleV1,
        event: ext_workspace_handle_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_workspace_handle_v1::Event::State { state: flags } => {
                let active = flags
                    .into_result()
                    .is_ok_and(|flags| flags.contains(ext_workspace_handle_v1::State::Active));
                state.workspace_active.insert(workspace.id(), active);
            }
            ext_workspace_handle_v1::Event::Removed => {
                state.workspace_active.remove(&workspace.id());
                for group in &mut state.groups {
                    group.workspaces.retain(|info| info.handle != *workspace);
                }
            }
            _ => {}
        }
    }
}

fn run_watch(connection: &Connection) -> Result<(), Box<dyn Error>> {
    let (globals, mut queue) = registry_queue_init::<State>(connection)?;
    let queue_handle = queue.handle();
    let registry = globals.registry();
    for global in globals.contents().clone_list() {
        if global.interface == WlOutput::interface().name {
            registry.bind::<WlOutput, _, _>(
                global.name,
                OUTPUT_VERSION.min(global.version),
                &queue_handle,
                (),
            );
        }
    }
    globals.bind::<ExtWorkspaceManagerV1, _, _>(&queue_handle, 1..=MANAGER_VERSION, ())?;
    let mut state = State::default();
    loop {
        queue.blocking_dispatch(&mut state)?;
        if state.report_pending {
            state.report_pending = false;
            state.report();
        }
    }
}

fn run_activate(
    connection: &Connection,
    output_name: &str,
    index: usize,
) -> Result<(), Box<dyn Error>> {
    let (globals, mut queue) = registry_queue_init::<State>(connection)?;
    let queue_handle = queue.handle();
    let registry = globals.registry();
    for global in globals.contents().clone_list() {
        if global.interface == WlOutput::interface().name {
            registry.bind::<WlOutput, _, _>(
                global.name,
                OUTPUT_VERSION.min(global.version),
                &queue_handle,
                (),
            );
        }
    }
    let manager =
        globals.bind::<ExtWorkspaceManagerV1, _, _>(&queue_handle, 1..=MANAGER_VERSION, ())?;
    let mut state = State::default();
    while !state.report_pending {
        queue.blocking_dispatch(&mut state)?;
    }
    let Some(workspace) = state.workspace_on_output(output_name, index) else {
        return Err(format!("no workspace {index} on {output_name}").into());
    };
    workspace.activate();
    manager.commit();
    queue.roundtrip(&mut state)?;
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let connection = Connection::connect_to_env()?;
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.as_slice() {
        [] => run_watch(&connection),
        [command, output_name, index] if command == ACTIVATE_COMMAND => {
            run_activate(&connection, output_name, index.parse()?)
        }
        _ => Err("usage: champ-de-mars-workspaces [activate OUTPUT INDEX]".into()),
    }
}
