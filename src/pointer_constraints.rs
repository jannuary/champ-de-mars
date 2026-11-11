use smithay::{
    delegate_pointer_constraints, delegate_relative_pointer,
    desktop::utils::bbox_from_surface_tree,
    input::pointer::PointerHandle,
    reexports::wayland_server::{DisplayHandle, Resource, protocol::wl_surface::WlSurface},
    utils::{Logical, Point, Rectangle},
    wayland::{
        compositor::{RectangleKind, RegionAttributes},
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
        _surface: &WlSurface,
        _pointer: &PointerHandle<Self>,
        _location: Point<f64, Logical>,
    ) {
    }
}

impl Desktop {
    pub fn refresh_pointer_constraint(&mut self) {
        let keyboard = self.seat.get_keyboard().unwrap();
        let keyboard_focus = keyboard
            .current_focus()
            .and_then(|focus| focus.wl_surface().map(|surface| surface.into_owned()));
        self.refresh_pointer_constraint_for_keyboard_focus(keyboard_focus);
    }

    // Smithay keeps the keyboard locked while it announces a focus change, so
    // that announcement has to pass the new focus along instead of asking for it.
    pub fn refresh_pointer_constraint_for_keyboard_focus(
        &mut self,
        keyboard_focus: Option<WlSurface>,
    ) {
        let pointer = self.seat.get_pointer().unwrap();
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
        let pointer = self.seat.get_pointer().unwrap();
        let (surface, surface_origin) = self.surface_under(location)?;
        with_pointer_constraint(&surface, &pointer, |constraint| {
            let constraint = constraint.filter(|constraint| constraint.is_active())?;
            let location_in_surface = (location - surface_origin).to_i32_round();
            let region_holds_pointer = constraint
                .region()
                .is_none_or(|region| region.contains(location_in_surface));
            if !region_holds_pointer {
                return None;
            }
            Some(match &*constraint {
                PointerConstraint::Locked(_) => PointerConstraintEffect::Locked,
                PointerConstraint::Confined(confined) => {
                    let surface_bounds =
                        bbox_from_surface_tree(&surface, surface_origin.to_i32_round());
                    let bounds = confined
                        .region()
                        .and_then(|region| region_bounds(region, surface_origin))
                        .unwrap_or(surface_bounds);
                    PointerConstraintEffect::ConfinedTo(bounds.to_f64())
                }
            })
        })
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
