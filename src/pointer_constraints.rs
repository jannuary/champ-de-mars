use smithay::{
    delegate_pointer_constraints, delegate_relative_pointer,
    desktop::utils::bbox_from_surface_tree,
    input::pointer::PointerHandle,
    reexports::wayland_server::{DisplayHandle, Resource, protocol::wl_surface::WlSurface},
    utils::{Logical, Point, Rectangle, Scale, Size},
    wayland::{
        compositor::{
            RectangleKind, RegionAttributes, SubsurfaceCachedState, get_parent, get_role,
            with_states,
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ActivePointerConstraint {
    Locked,
    Confined,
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
            let target = match self.fullscreen_fill_for_surface(surface) {
                Some(stretch) => Point::from((
                    origin.x + location.x * stretch.x,
                    origin.y + location.y * stretch.y,
                )),
                None => origin + location,
            };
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
        let mut offset = Point::<i32, Logical>::default();
        let mut root = target.clone();
        while let Some(parent) = get_parent(&root) {
            if get_role(&root) == Some("subsurface") {
                offset += with_states(&root, |states| {
                    states
                        .cached_state
                        .get::<SubsurfaceCachedState>()
                        .current()
                        .location
                });
            }
            root = parent;
        }
        for window in self.placed_windows() {
            let Some(window_surface) = window.wl_surface() else {
                continue;
            };
            if window_surface.as_ref() != &root {
                continue;
            }
            let Some(location) = self.space.element_location(window) else {
                continue;
            };
            if let Some((rect, stretch)) = self.fullscreen_fill(window) {
                let geometry_loc = window.geometry().loc;
                return Some(Point::from((
                    rect.loc.x as f64 + (offset.x - geometry_loc.x) as f64 * stretch.x,
                    rect.loc.y as f64 + (offset.y - geometry_loc.y) as f64 * stretch.y,
                )));
            }
            let render_location = location - window.geometry().loc;
            return Some((render_location + offset).to_f64());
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
        // Constraints attach to a surface of the client's tree (usually the toplevel);
        // the pointer may currently sit over a child surface of the same window.
        let mut root = surface.clone();
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        let constraint_applies = self.pointer_constraint_applies_to(&root, keyboard_focus);
        with_pointer_constraint(&root, &pointer, |constraint| {
            let Some(constraint) = constraint else {
                return;
            };
            match (constraint.is_active(), constraint_applies) {
                (false, true) => {
                    let details = match &*constraint {
                        PointerConstraint::Locked(locked) => format!(
                            "locked, region={:?}",
                            locked.region().map(|region| region.rects.clone())
                        ),
                        PointerConstraint::Confined(confined) => format!(
                            "confined, region={:?}",
                            confined.region().map(|region| region.rects.clone())
                        ),
                    };
                    tracing::info!("activating a pointer constraint: {details}");
                    constraint.activate();
                }
                (true, false) => {
                    tracing::info!(
                        "deactivating a pointer constraint: the keyboard focus left the constrained client"
                    );
                    constraint.deactivate();
                }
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
        let stretch = self.fullscreen_fill_for_surface(&surface);
        let kind = self
            .constraint_kind_on(&surface, &pointer, location, surface_origin, stretch)
            .or_else(|| {
                // The client may hold the constraint on its toplevel while the
                // pointer sits over a child surface of the same window.
                let mut root = surface.clone();
                while let Some(parent) = get_parent(&root) {
                    root = parent;
                }
                if root == surface {
                    return None;
                }
                let root_origin = self.surface_global_origin(&root)?;
                let root_stretch = self.fullscreen_fill_for_surface(&root);
                self.constraint_kind_on(&root, &pointer, location, root_origin, root_stretch)
            })?;
        match kind {
            ConstraintKind::Locked => Some(PointerConstraintEffect::Locked),
            ConstraintKind::Confined(Some(bounds)) => {
                // A region may legally extend past the client's own window (X11
                // confine rectangles are translated by Xwayland); the pointer
                // should still never leave the window it belongs to.
                let surface_bounds =
                    bbox_from_surface_tree(&surface, surface_origin.to_i32_round());
                let surface_bounds = match stretch {
                    Some(stretch) => scale_rectangle(surface_bounds, surface_origin, stretch),
                    None => surface_bounds,
                };
                let bounds = bounds
                    .to_f64()
                    .intersection(surface_bounds.to_f64())
                    .unwrap_or_else(|| bounds.to_f64());
                Some(PointerConstraintEffect::ConfinedTo(bounds))
            }
            ConstraintKind::Confined(None) => {
                let surface_bounds =
                    bbox_from_surface_tree(&surface, surface_origin.to_i32_round());
                let surface_bounds = match stretch {
                    Some(stretch) => scale_rectangle(surface_bounds, surface_origin, stretch),
                    None => surface_bounds,
                };
                Some(PointerConstraintEffect::ConfinedTo(surface_bounds.to_f64()))
            }
        }
    }

    fn constraint_kind_on(
        &self,
        surface: &WlSurface,
        pointer: &PointerHandle<Self>,
        location: Point<f64, Logical>,
        surface_origin: Point<f64, Logical>,
        stretch: Option<Scale<f64>>,
    ) -> Option<ConstraintKind> {
        with_pointer_constraint(surface, pointer, |constraint| {
            let constraint = constraint.filter(|constraint| constraint.is_active())?;
            let location_in_surface = match stretch {
                Some(stretch) => Point::from((
                    (location.x - surface_origin.x) / stretch.x,
                    (location.y - surface_origin.y) / stretch.y,
                ))
                .to_i32_round(),
                None => (location - surface_origin).to_i32_round(),
            };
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
                        .and_then(|region| region_bounds(region, surface_origin, stretch)),
                ),
            })
        })
    }

    pub fn active_pointer_constraint_on_focus(&self) -> Option<ActivePointerConstraint> {
        let pointer = self.pointer.clone();
        let surface = pointer.current_focus()?;
        let mut root = surface;
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        with_pointer_constraint(&root, &pointer, |constraint| {
            let constraint = constraint.filter(|constraint| constraint.is_active())?;
            Some(match &*constraint {
                PointerConstraint::Locked(_) => ActivePointerConstraint::Locked,
                PointerConstraint::Confined(_) => ActivePointerConstraint::Confined,
            })
        })
    }

    /// The surface whose active pointer constraint holds the pointer at `location`,
    /// with its global origin — used to keep pointer focus on the constrained client
    /// even when the clamped position sits under some other surface.
    pub fn constrained_surface_focus(
        &self,
        location: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        let pointer = self.pointer.clone();
        let (surface, surface_origin) = self.surface_under(location)?;
        let is_active_on = |candidate: &WlSurface| {
            with_pointer_constraint(candidate, &pointer, |constraint| {
                constraint.is_some_and(|constraint| constraint.is_active())
            })
        };
        if is_active_on(&surface) {
            return Some((surface, surface_origin));
        }
        let mut root = surface.clone();
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        if root != surface && is_active_on(&root) {
            let root_origin = self.surface_global_origin(&root)?;
            return Some((root, root_origin));
        }
        None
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

enum ConstraintKind {
    Locked,
    Confined(Option<Rectangle<i32, Logical>>),
}

fn region_bounds(
    region: &RegionAttributes,
    surface_origin: Point<f64, Logical>,
    stretch: Option<Scale<f64>>,
) -> Option<Rectangle<i32, Logical>> {
    let merged = region
        .rects
        .iter()
        .filter(|(kind, _)| matches!(kind, RectangleKind::Add))
        .map(|(_, rectangle)| *rectangle)
        .reduce(|first, second| first.merge(second))?;
    match stretch {
        Some(stretch) => Some(scale_rectangle(
            Rectangle::new(merged.loc + surface_origin.to_i32_round(), merged.size),
            surface_origin,
            stretch,
        )),
        None => Some(Rectangle::new(
            merged.loc + surface_origin.to_i32_round(),
            merged.size,
        )),
    }
}

fn scale_rectangle(
    bounds: Rectangle<i32, Logical>,
    surface_origin: Point<f64, Logical>,
    stretch: Scale<f64>,
) -> Rectangle<i32, Logical> {
    let relative = bounds.loc - surface_origin.to_i32_round();
    Rectangle::new(
        Point::from((
            surface_origin.x + relative.x as f64 * stretch.x,
            surface_origin.y + relative.y as f64 * stretch.y,
        ))
        .to_i32_round(),
        Size::from((
            (bounds.size.w as f64 * stretch.x).round() as i32,
            (bounds.size.h as f64 * stretch.y).round() as i32,
        )),
    )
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
