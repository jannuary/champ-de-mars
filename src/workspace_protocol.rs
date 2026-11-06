use smithay::{
    output::Output,
    reexports::{
        wayland_protocols::ext::workspace::v1::server::{
            ext_workspace_group_handle_v1::{self, ExtWorkspaceGroupHandleV1},
            ext_workspace_handle_v1::{self, ExtWorkspaceHandleV1},
            ext_workspace_manager_v1::{self, ExtWorkspaceManagerV1},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
            backend::ClientId,
        },
    },
};

use crate::state::{Desktop, client_is_outside_any_sandbox};

const MANAGER_VERSION: u32 = 1;

#[derive(Default)]
pub struct WorkspaceProtocolState {
    managers: Vec<ManagerInstance>,
    pending_activation: Option<(Output, usize)>,
}

struct ManagerInstance {
    manager: ExtWorkspaceManagerV1,
    groups: Vec<GroupInstance>,
}

struct GroupInstance {
    output: Output,
    handle: ExtWorkspaceGroupHandleV1,
    workspaces: Vec<WorkspaceInstance>,
}

struct WorkspaceInstance {
    handle: ExtWorkspaceHandleV1,
    active: bool,
}

struct MonitorSnapshot {
    output: Output,
    active_flags: Vec<bool>,
}

pub fn advertise_workspace_protocol(display_handle: &DisplayHandle) {
    display_handle.create_global::<Desktop, ExtWorkspaceManagerV1, _>(MANAGER_VERSION, ());
}

fn snapshot(desktop: &Desktop) -> Vec<MonitorSnapshot> {
    desktop
        .monitors
        .iter()
        .map(|monitor| MonitorSnapshot {
            output: monitor.output.clone(),
            active_flags: (0..monitor.workspaces.len())
                .map(|index| index == monitor.active_workspace_index)
                .collect(),
        })
        .collect()
}

fn state_for(active: bool) -> ext_workspace_handle_v1::State {
    match active {
        true => ext_workspace_handle_v1::State::Active,
        false => ext_workspace_handle_v1::State::empty(),
    }
}

fn create_group(
    manager: &ExtWorkspaceManagerV1,
    client: &Client,
    display_handle: &DisplayHandle,
    output: &Output,
) -> Option<GroupInstance> {
    let handle = client
        .create_resource::<ExtWorkspaceGroupHandleV1, _, Desktop>(
            display_handle,
            manager.version(),
            (),
        )
        .ok()?;
    manager.workspace_group(&handle);
    handle.capabilities(ext_workspace_group_handle_v1::GroupCapabilities::empty());
    for wl_output in output.client_outputs(client) {
        handle.output_enter(&wl_output);
    }
    Some(GroupInstance {
        output: output.clone(),
        handle,
        workspaces: Vec::new(),
    })
}

fn create_workspace(
    manager: &ExtWorkspaceManagerV1,
    client: &Client,
    display_handle: &DisplayHandle,
    index: usize,
    active: bool,
) -> Option<WorkspaceInstance> {
    let handle = client
        .create_resource::<ExtWorkspaceHandleV1, _, Desktop>(display_handle, manager.version(), ())
        .ok()?;
    manager.workspace(&handle);
    handle.id(format!("workspace-{}", index + 1));
    handle.name((index + 1).to_string());
    handle.capabilities(ext_workspace_handle_v1::WorkspaceCapabilities::Activate);
    handle.state(state_for(active));
    Some(WorkspaceInstance { handle, active })
}

fn sync_group(
    manager: &ExtWorkspaceManagerV1,
    client: &Client,
    display_handle: &DisplayHandle,
    group: &mut GroupInstance,
    active_flags: &[bool],
) -> bool {
    let mut changed = false;
    while group.workspaces.len() > active_flags.len() {
        if let Some(removed) = group.workspaces.pop() {
            group.handle.workspace_leave(&removed.handle);
            removed.handle.removed();
        }
        changed = true;
    }
    for (index, active) in active_flags.iter().enumerate() {
        match group.workspaces.get_mut(index) {
            Some(existing) if existing.active != *active => {
                existing.handle.state(state_for(*active));
                existing.active = *active;
                changed = true;
            }
            Some(_) => {}
            None => {
                if let Some(created) =
                    create_workspace(manager, client, display_handle, index, *active)
                {
                    group.handle.workspace_enter(&created.handle);
                    group.workspaces.push(created);
                }
                changed = true;
            }
        }
    }
    changed
}

pub fn sync_workspace_protocol(desktop: &mut Desktop) {
    crate::foreign_toplevel::sync_foreign_toplevel_protocol(desktop);
    let snapshots = snapshot(desktop);
    let display_handle = desktop.display_handle.clone();
    for instance in &mut desktop.workspace_protocol.managers {
        let Some(client) = instance.manager.client() else {
            continue;
        };
        let mut changed = false;
        for monitor in &snapshots {
            let group_index = match instance
                .groups
                .iter()
                .position(|group| group.output == monitor.output)
            {
                Some(index) => index,
                None => {
                    let Some(group) =
                        create_group(&instance.manager, &client, &display_handle, &monitor.output)
                    else {
                        continue;
                    };
                    instance.groups.push(group);
                    changed = true;
                    instance.groups.len() - 1
                }
            };
            changed |= sync_group(
                &instance.manager,
                &client,
                &display_handle,
                &mut instance.groups[group_index],
                &monitor.active_flags,
            );
        }
        if changed {
            instance.manager.done();
        }
    }
}

fn locate_workspace(desktop: &Desktop, handle: &ExtWorkspaceHandleV1) -> Option<(Output, usize)> {
    desktop
        .workspace_protocol
        .managers
        .iter()
        .flat_map(|instance| instance.groups.iter())
        .find_map(|group| {
            let index = group
                .workspaces
                .iter()
                .position(|workspace| workspace.handle == *handle)?;
            Some((group.output.clone(), index))
        })
}

fn apply_pending_activation(desktop: &mut Desktop) {
    let Some((output, index)) = desktop.workspace_protocol.pending_activation.take() else {
        return;
    };
    let Some(monitor_index) = desktop
        .monitors
        .iter()
        .position(|monitor| monitor.output == output)
    else {
        return;
    };
    if index < desktop.monitors[monitor_index].workspaces.len() {
        desktop.show_workspace(monitor_index, index);
    }
}

impl GlobalDispatch<ExtWorkspaceManagerV1, ()> for Desktop {
    fn bind(
        desktop: &mut Desktop,
        _display_handle: &DisplayHandle,
        _client: &Client,
        resource: New<ExtWorkspaceManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Desktop>,
    ) {
        let manager = data_init.init(resource, ());
        desktop.workspace_protocol.managers.push(ManagerInstance {
            manager,
            groups: Vec::new(),
        });
        sync_workspace_protocol(desktop);
    }

    fn can_view(client: Client, _global_data: &()) -> bool {
        client_is_outside_any_sandbox(&client)
    }
}

impl Dispatch<ExtWorkspaceManagerV1, ()> for Desktop {
    fn request(
        desktop: &mut Desktop,
        _client: &Client,
        manager: &ExtWorkspaceManagerV1,
        request: ext_workspace_manager_v1::Request,
        _data: &(),
        _display_handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Desktop>,
    ) {
        match request {
            ext_workspace_manager_v1::Request::Commit => apply_pending_activation(desktop),
            ext_workspace_manager_v1::Request::Stop => {
                desktop
                    .workspace_protocol
                    .managers
                    .retain(|instance| instance.manager != *manager);
                manager.finished();
            }
            _ => {}
        }
    }

    fn destroyed(
        desktop: &mut Desktop,
        _client: ClientId,
        manager: &ExtWorkspaceManagerV1,
        _data: &(),
    ) {
        desktop
            .workspace_protocol
            .managers
            .retain(|instance| instance.manager != *manager);
    }
}

impl Dispatch<ExtWorkspaceGroupHandleV1, ()> for Desktop {
    fn request(
        _desktop: &mut Desktop,
        _client: &Client,
        _group: &ExtWorkspaceGroupHandleV1,
        _request: ext_workspace_group_handle_v1::Request,
        _data: &(),
        _display_handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Desktop>,
    ) {
    }

    fn destroyed(
        desktop: &mut Desktop,
        _client: ClientId,
        group: &ExtWorkspaceGroupHandleV1,
        _data: &(),
    ) {
        for instance in &mut desktop.workspace_protocol.managers {
            instance
                .groups
                .retain(|candidate| candidate.handle != *group);
        }
    }
}

impl Dispatch<ExtWorkspaceHandleV1, ()> for Desktop {
    fn request(
        desktop: &mut Desktop,
        _client: &Client,
        workspace: &ExtWorkspaceHandleV1,
        request: ext_workspace_handle_v1::Request,
        _data: &(),
        _display_handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Desktop>,
    ) {
        if let ext_workspace_handle_v1::Request::Activate = request {
            desktop.workspace_protocol.pending_activation = locate_workspace(desktop, workspace);
        }
    }

    fn destroyed(
        desktop: &mut Desktop,
        _client: ClientId,
        workspace: &ExtWorkspaceHandleV1,
        _data: &(),
    ) {
        for instance in &mut desktop.workspace_protocol.managers {
            for group in &mut instance.groups {
                group
                    .workspaces
                    .retain(|candidate| candidate.handle != *workspace);
            }
        }
    }
}
