use smithay::{
    backend::renderer::utils::RendererSurfaceStateUserData,
    delegate_pointer_constraints, delegate_relative_pointer,
    desktop::utils::bbox_from_surface_tree,
    input::pointer::PointerHandle,
    reexports::wayland_server::{DisplayHandle, Resource, protocol::wl_surface::WlSurface},
    utils::{Logical, Point, Rectangle},
    wayland::{
        compositor::{
            RectangleKind, RegionAttributes, TraversalAction, with_surface_tree_downward,
        },
        pointer_constraints::{
            PointerConstraint, PointerConstraintsHandler, PointerConstraintsState,
            with_pointer_constraint,
        },
        relative_pointer::RelativePointerManagerState,
        seat::WaylandFocus,
    },
};

use crate::state::Desktop;

const LAST_INSIDE_PIXEL_OFFSET: f64 = 1.0;

pub enum PointerConstraintEffect {
    Locked,
    ConfinedTo(Rectangle<f64, Logical>),
}

pub fn advertise_pointer_constraint_protocols(display_handle: &DisplayHandle) {
    PointerConstraintsState::new::<Desktop>(display_handle);
    RelativePointerManagerState::new::<Desktop>(display_handle);
}

delegate_pointer_constraints!(Desktop);
delegate_relative_pointer!(Desktop);

impl PointerConstraintsHandler for Desktop {
    fn new_constraint(&mut self, _surface: &WlSurface, _pointer: &PointerHandle<Self>) {
        self.refresh_pointer_constraint();
    }

    fn cursor_position_hint(
        &mut self,
        surface: &WlSurface,
        pointer: &PointerHandle<Self>,
        location: Point<f64, Logical>,
    ) {
        if let Some(origin) = self.surface_global_origin(surface) {
            let target = origin + location;
            tracing::info!(
                "cursor position hint {:?} -> warp pointer from {:?} to {:?}",
                location,
                pointer.current_location(),
                target,
            );
            pointer.set_location(target);
        } else {
            tracing::warn!(
                "cursor position hint {:?} ignored: surface origin unknown",
                location
            );
        }
    }
}

impl Desktop {
    fn surface_global_origin(&self, target: &WlSurface) -> Option<Point<f64, Logical>> {
        for window in self.placed_windows() {
            let root = window.wl_surface()?;
            let window_location = self.space.element_location(window)?.to_f64();
            if *root == *target {
                return Some(window_location);
            }
            let mut found = None;
            with_surface_tree_downward(
                &root,
                Point::<f64, Logical>::default(),
                |_, states, offset| {
                    let view_offset = states
                        .data_map
                        .get::<RendererSurfaceStateUserData>()
                        .and_then(|data| data.lock().ok())
                        .and_then(|state| state.view())
                        .map(|view| view.offset.to_f64());
                    match view_offset {
                        Some(view_offset) => TraversalAction::DoChildren(*offset + view_offset),
                        None => TraversalAction::SkipChildren,
                    }
                },
                |surface, _, offset| {
                    if surface == target {
                        found = Some(window_location + *offset);
                    }
                },
                |_, _, _| true,
            );
            if found.is_some() {
                return found;
            }
        }
        None
    }

    pub fn refresh_pointer_constraint(&mut self) {
        let keyboard = self.keyboard.clone();
        let keyboard_focus = keyboard
            .current_focus()
            .and_then(|focus| focus.wl_surface().map(|surface| surface.into_owned()));
        let pointer = self.pointer.clone();
        let Some(surface) = pointer.current_focus() else {
            return;
        };
        let constraint_applies = self.pointer_constraint_applies_to(&surface, keyboard_focus);
        with_pointer_constraint(&surface, &pointer, |constraint| {
            let Some(constraint) = constraint else {
                return;
            };
            match (constraint.is_active(), constraint_applies) {
                (false, true) => constraint.activate(),
                (true, false) => constraint.deactivate(),
                _ => {}
            }
        });
    }

    pub fn pointer_constraint_effect_at(
        &self,
        location: Point<f64, Logical>,
    ) -> Option<PointerConstraintEffect> {
        let pointer = self.pointer.clone();
        let (surface, surface_origin) = self.surface_under(location)?;
        enum ConstraintKind {
            Locked,
            Confined(Option<Rectangle<i32, Logical>>),
        }
        let kind = with_pointer_constraint(&surface, &pointer, |constraint| {
            let constraint = constraint.filter(|constraint| constraint.is_active())?;
            let location_in_surface = (location - surface_origin).to_i32_round();
            let region_holds_pointer = constraint
                .region()
                .is_none_or(|region| region.contains(location_in_surface));
            if !region_holds_pointer {
                return None;
            }
            Some(match &*constraint {
                PointerConstraint::Locked(_) => ConstraintKind::Locked,
                PointerConstraint::Confined(confined) => ConstraintKind::Confined(
                    confined
                        .region()
                        .and_then(|region| region_bounds(region, surface_origin)),
                ),
            })
        })?;
        match kind {
            ConstraintKind::Locked => Some(PointerConstraintEffect::Locked),
            ConstraintKind::Confined(Some(bounds)) => {
                Some(PointerConstraintEffect::ConfinedTo(bounds.to_f64()))
            }
            ConstraintKind::Confined(None) => {
                let surface_bounds =
                    bbox_from_surface_tree(&surface, surface_origin.to_i32_round());
                Some(PointerConstraintEffect::ConfinedTo(surface_bounds.to_f64()))
            }
        }
    }

    fn pointer_constraint_applies_to(
        &self,
        surface: &WlSurface,
        keyboard_focus: Option<WlSurface>,
    ) -> bool {
        if self.session_is_locked() || self.overview_is_open || self.dragged_window.is_some() {
            return false;
        }
        let Some(focused_surface) = keyboard_focus else {
            return false;
        };
        let focused_client = self.display_handle.get_client(focused_surface.id());
        let constrained_client = self.display_handle.get_client(surface.id());
        match (focused_client, constrained_client) {
            (Ok(focused_client), Ok(constrained_client)) => {
                focused_client.id() == constrained_client.id()
            }
            _ => false,
        }
    }
}

fn region_bounds(
    region: &RegionAttributes,
    surface_origin: Point<f64, Logical>,
) -> Option<Rectangle<i32, Logical>> {
    region
        .rects
        .iter()
        .filter(|(kind, _)| matches!(kind, RectangleKind::Add))
        .map(|(_, rectangle)| *rectangle)
        .reduce(|first, second| first.merge(second))
        .map(|bounds| Rectangle::new(bounds.loc + surface_origin.to_i32_round(), bounds.size))
}

pub fn clamp_into(
    location: Point<f64, Logical>,
    bounds: Rectangle<f64, Logical>,
) -> Point<f64, Logical> {
    (
        location.x.clamp(
            bounds.loc.x,
            bounds.loc.x + bounds.size.w - LAST_INSIDE_PIXEL_OFFSET,
        ),
        location.y.clamp(
            bounds.loc.y,
            bounds.loc.y + bounds.size.h - LAST_INSIDE_PIXEL_OFFSET,
        ),
    )
        .into()
}
